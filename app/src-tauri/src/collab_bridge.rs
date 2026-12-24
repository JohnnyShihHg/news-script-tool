//! 協作視窗生命週期、房間 URL、IPC / Hash 通道與健康診斷。

use crate::collab_scripts::{
    build_room_switch_prepare_script, COLLAB_ACTIVITY_SCRIPT, COLLAB_CLEAR_CACHE_SCRIPT,
    COLLAB_GUARD_CONFIG_SCRIPT, COLLAB_GUARD_SCRIPT, COLLAB_IDLE_SCRIPT, SCRAPE_SCRIPT,
};
use crate::storage::{log_decision, state_file};
use crate::{lock_or_recover, require_main_window, AppState, PendingScrape};
use serde::Serialize;
use tauri::Manager;

pub(crate) const COLLAB_WINDOW_LABEL: &str = "collab";
static NEXT_COLLAB_REQUEST_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
pub(crate) const COLLAB_URL: &str =
    "https://small-helper-4-20260724.ebclan1.chatgpt.site/helper4";
pub(crate) const DEFAULT_COLLAB_ROOM: &str = "helper4-blank-room-20260724";
pub(crate) const COLLAB_EVAL_TIMEOUT: &str =
    "逾時（10 秒）。請按「診斷協作連線」查看實際原因。";
pub(crate) const COLLAB_COMPARE_TIMEOUT_PREFIX: &str = "[比對逾時]";

/// 正規化小幫手房間名稱（空白轉 `-`，僅保留英數字／底線／`-`／中文）。
pub(crate) fn normalize_collab_room(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
            continue;
        }
        let ok = ch.is_ascii_alphanumeric()
            || ch == '_'
            || ch == '-'
            || ('\u{4e00}'..='\u{9fa5}').contains(&ch);
        if ok {
            out.push(ch);
            prev_dash = ch == '-';
        }
    }
    out.trim_end_matches('-').to_string()
}

/// 驗證使用者自訂的協作工具網址（空白＝沿用預設；非空白須為含主機名的 http/https 網址）。
pub(crate) fn validate_collab_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let url = tauri::Url::parse(trimmed)
        .map_err(|e| format!("協作工具網址格式錯誤（{trimmed}）：{e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!(
            "協作工具網址必須是 http:// 或 https:// 開頭的完整網址：{trimmed}"
        ));
    }
    Ok(())
}

/// 組合協作工具網址與房間參數：
/// - `base_url` 空白時使用預設網址並一律帶 `?room=`（避免殘留舊房 localStorage）。
/// - `base_url` 有自訂網址時，若有填 `room` 就覆寫 `?room=`；`room` 空白則保留原網址。
pub(crate) fn build_collab_url(base_url: &str, room: &str) -> Result<tauri::Url, String> {
    let raw_base = base_url.trim();
    let is_default_base = raw_base.is_empty();
    let mut url = tauri::Url::parse(if is_default_base { COLLAB_URL } else { raw_base })
        .map_err(|e| format!("協作工具網址格式錯誤：{e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("協作工具網址必須是 http:// 或 https:// 開頭的完整網址".to_string());
    }
    let norm = normalize_collab_room(room);
    let room_to_set = if !norm.is_empty() {
        Some(norm.as_str())
    } else if is_default_base {
        Some(DEFAULT_COLLAB_ROOM)
    } else {
        None
    };
    if let Some(effective) = room_to_set {
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| k != "room")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.set_query(None);
        {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in kept {
                pairs.append_pair(&k, &v);
            }
            pairs.append_pair("room", effective);
        }
    }
    Ok(url)
}

fn collab_url_origin_path(url: &tauri::Url) -> (String, Option<u16>, String) {
    (
        format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default()),
        url.port_or_known_default(),
        url.path().to_string(),
    )
}

pub(crate) fn collab_url_room(url: &tauri::Url) -> String {
    let raw = url
        .query_pairs()
        .find(|(k, _)| k == "room")
        .map(|(_, v)| normalize_collab_room(&v))
        .unwrap_or_default();
    if raw == DEFAULT_COLLAB_ROOM {
        String::new()
    } else {
        raw
    }
}

#[derive(Default)]
pub(crate) struct CollabPage {
    opened_at: Option<std::time::Instant>,
    started: u32,
    finished: u32,
    host: String,
}

#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CollabIdle {
    pub(crate) idle: Option<u64>,
    pub(crate) synced_at: Option<u64>,
    pub(crate) pushed_at: Option<u64>,
    pub(crate) room: Option<String>,
}

pub(crate) fn split_idle_reply(text: &str) -> (CollabIdle, Option<String>) {
    let text = text.trim();
    let (head, report) = match text.split_once('|') {
        Some((head, report)) => (head, Some(report.to_string())),
        None => (text, None),
    };
    let mut parts = head.split(',').map(str::trim);
    let idle = parts.next().and_then(|s| s.parse().ok());
    let time = |s: Option<&str>| s.and_then(|s| s.parse::<u64>().ok()).filter(|&t| t > 0);
    let synced_at = time(parts.next());
    let pushed_at = time(parts.next());
    let room = parts
        .next()
        .map(normalize_collab_room)
        .filter(|s| !s.is_empty());
    (
        CollabIdle {
            idle,
            synced_at,
            pushed_at,
            room,
        },
        report,
    )
}

pub(crate) fn auto_reload_log_line(report: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(report).unwrap_or(serde_json::Value::Null);
    let num = |k: &str| v.get(k).and_then(|x| x.as_i64());
    let at = v.get("at").and_then(|x| x.as_str()).unwrap_or("");
    let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("");
    format!(
        "[重整] 協作視窗卡在「{status}」{} 秒，守門員自動重整（上次推送 {} 秒前；重整時間 {at}）",
        num("seconds").map_or("?".into(), |n| n.to_string()),
        num("lastPushAgo").map_or("?".into(), |n| n.to_string()),
    )
}

/// 寬容 UTF-8 解碼，供 probe 回傳的 `encodeURIComponent` 錯誤訊息轉可讀文字。
pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn webview_version_text() -> String {
    tauri::webview_version().unwrap_or_else(|e| format!("讀不到（{e}）"))
}

fn collab_env_line(app: &tauri::AppHandle) -> String {
    let st = app.state::<AppState>();
    let pg = lock_or_recover(&st.collab_page);
    let secs = pg.opened_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
    format!(
        "WebView2 {}｜視窗開了 {secs} 秒｜開始載入 {} 次、載完 {} 次{}",
        webview_version_text(),
        pg.started,
        pg.finished,
        if pg.host.is_empty() {
            String::new()
        } else {
            format!("｜{}", pg.host)
        }
    )
}

/// 透過 `location.hash` 回傳 probe 結果（不經過 IPC），`tries` × 100 ms 逾時回 None。
async fn probe_collab_by_hash(
    collab: &tauri::WebviewWindow,
    body: &str,
    tries: u32,
) -> Result<Option<String>, String> {
    let script = format!(
        "(function() {{ function report(s) {{ location.hash = 'PROBE-' + encodeURIComponent(s); }}\n{body}\n}})();"
    );
    collab.eval(&script).map_err(|e| e.to_string())?;
    let mut found: Option<String> = None;
    for _ in 0..tries {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if let Some(frag) = collab
            .url()
            .ok()
            .and_then(|u| u.fragment().map(str::to_string))
        {
            if let Some(rest) = frag.strip_prefix("PROBE-") {
                found = Some(percent_decode(rest));
                break;
            }
        }
    }
    let _ = collab.eval("history.replaceState(null, '', location.pathname + location.search);");
    Ok(found)
}

/// 取得協作操作排隊鎖（逾時 30 秒防死鎖）。
pub(crate) async fn collab_turn<'a>(
    state: &'a tauri::State<'_, AppState>,
) -> Result<tokio::sync::MutexGuard<'a, ()>, String> {
    match tokio::time::timeout(
        std::time::Duration::from_secs(30),
        state.collab_turn.lock(),
    )
    .await
    {
        Ok(guard) => Ok(guard),
        Err(_) => Err(
            "另一個協作操作還在進行中（等了 30 秒）。請等它跑完再試；一直出現請回報。"
                .to_string(),
        ),
    }
}

/// 執行協作視窗腳本並等待 IPC 回覆（呼叫前必須已持有 `collab_turn`）。
async fn eval_in_collab_locked_timeout(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    script: &str,
    timeout: std::time::Duration,
) -> Result<String, String> {
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗，請先點「開啟協作工具」。".to_string())?;

    let id = NEXT_COLLAB_REQUEST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = tokio::sync::oneshot::channel();
    *lock_or_recover(&state.scrape_reply) = Some(PendingScrape { id, tx });

    collab
        .eval(format!("window.__nstReqId = {id};\n{script}"))
        .map_err(|e| e.to_string())?;

    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(Ok(text))) => Ok(text),
        Ok(Ok(Err(e))) => Err(e),
        Ok(Err(_)) => Err("與協作工具溝通時發生內部錯誤（channel closed）。".to_string()),
        Err(_) => {
            *lock_or_recover(&state.scrape_reply) = None;
            Err(COLLAB_EVAL_TIMEOUT.to_string())
        }
    }
}

/// 執行協作視窗腳本並等待 IPC 回覆（預設 10 秒逾時；呼叫前必須已持有 `collab_turn`）。
pub(crate) async fn eval_in_collab_locked(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    script: &str,
) -> Result<String, String> {
    eval_in_collab_locked_timeout(app, state, script, std::time::Duration::from_secs(10)).await
}

pub(crate) async fn eval_in_collab_and_wait(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    script: &str,
) -> Result<String, String> {
    let _turn = collab_turn(state).await?;
    eval_in_collab_locked(app, state, script).await
}

pub(crate) async fn scrape_collab_text(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
) -> Result<String, String> {
    eval_in_collab_and_wait(app, state, SCRAPE_SCRIPT).await
}

/// 寫入逾時轉為 `[未就緒]`（同步腳本多半已寫入，讓前端下一輪重新比對而非停掉自動刷新）。
pub(crate) fn append_error_for_frontend(e: &str) -> String {
    if e == COLLAB_EVAL_TIMEOUT {
        "[未就緒] 寫入腳本已送出，但 10 秒內沒收到協作視窗的回覆，稿子可能已經寫進文件。下一輪會重新讀文件確認，不會重複寫。".to_string()
    } else {
        e.to_string()
    }
}

/// 比對讀頁 10 秒逾時轉為 `[比對逾時]`（不中斷自動刷新，由前端下一輪重試並顯示警告）；
/// 「協作視窗沒開」等需要人工介入的錯誤維持原樣回傳。
pub(crate) fn compare_error_for_frontend(e: &str) -> String {
    if e == COLLAB_EVAL_TIMEOUT {
        format!(
            "{COLLAB_COMPARE_TIMEOUT_PREFIX} 協作視窗 10 秒內沒有回應（頁面可能正在載入或忙碌），本輪略過比對與寫入，下一輪會自動重試。"
        )
    } else {
        e.to_string()
    }
}

/// 寫入前重讀文件 10 秒逾時轉為 `[比對逾時]`（此時尚未送出寫入腳本，絕不當成「可能已寫入」，
/// 由前端下一輪重試、不中斷自動刷新）；「協作視窗沒開」等其他錯誤維持原樣回傳。
pub(crate) fn pre_write_scrape_error_for_frontend(e: &str) -> String {
    if e == COLLAB_EVAL_TIMEOUT {
        format!(
            "{COLLAB_COMPARE_TIMEOUT_PREFIX} 寫入前重讀協作文件 10 秒逾時（尚未送出寫入），下一輪會自動重試。"
        )
    } else {
        e.to_string()
    }
}

#[tauri::command]
pub async fn open_collab_window(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let (configured_url, configured_room) = {
        let cfg = lock_or_recover(&state.config);
        (cfg.inews.collab_url.clone(), cfg.inews.collab_room.clone())
    };
    let target_url = build_collab_url(&configured_url, &configured_room)?;
    let target_room = collab_url_room(&target_url);
    if let Some(w) = app.get_webview_window(COLLAB_WINDOW_LABEL) {
        let needs_switch = |win: &tauri::WebviewWindow| {
            let current_url = win.url().ok();
            let current_room = current_url.as_ref().map(collab_url_room).unwrap_or_default();
            let base_changed = current_url
                .as_ref()
                .is_none_or(|u| collab_url_origin_path(u) != collab_url_origin_path(&target_url));
            (base_changed, current_room != target_room)
        };
        let (base_changed, room_changed) = needs_switch(&w);
        if base_changed || room_changed {
            // 僅在真的要切房／換網址時才非同步等待 collab_turn 鎖一次，避免與進行中的寫入／校正互撞，
            // 且絕不在持鎖內再呼叫會重取 collab_turn 的函式。
            let _turn = collab_turn(&state).await?;
            let (base_changed, room_changed) = needs_switch(&w);
            if base_changed || room_changed {
                let display = if target_room.is_empty() {
                    DEFAULT_COLLAB_ROOM
                } else {
                    target_room.as_str()
                };
                if base_changed {
                    log_decision(&format!("[協作] 協作視窗切換網址 → {target_url}"));
                } else {
                    log_decision(&format!("[協作] 協作視窗切換房間 → {display}"));
                }
                let prepare_js = build_room_switch_prepare_script(&target_room);
                if let Err(e) = eval_in_collab_locked_timeout(
                    &app,
                    &state,
                    &prepare_js,
                    std::time::Duration::from_secs(2),
                )
                .await
                {
                    log_decision(&format!("[協作] 切房前放行腳本未於 2 秒內回應，仍繼續切換：{e}"));
                }
                w.navigate(target_url).map_err(|e| e.to_string())?;
            }
        }
        w.show().map_err(|e| e.to_string())?;
        w.set_focus().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    *lock_or_recover(&app.state::<AppState>().collab_page) = CollabPage {
        opened_at: Some(std::time::Instant::now()),
        ..Default::default()
    };
    let display = if target_room.is_empty() {
        DEFAULT_COLLAB_ROOM
    } else {
        target_room.as_str()
    };
    log_decision(&format!(
        "[協作] 開啟協作工具視窗（房間 {display}，WebView2 {}，App {}）",
        webview_version_text(),
        app.package_info().version
    ));
    let reset_file = state_file("collab-cache-reset").filter(|f| f.exists());
    let mut builder = tauri::WebviewWindowBuilder::new(
        &app,
        COLLAB_WINDOW_LABEL,
        tauri::WebviewUrl::External(target_url),
    );
    if let Some(f) = &reset_file {
        builder = builder.initialization_script(COLLAB_CLEAR_CACHE_SCRIPT);
        let why = std::fs::read_to_string(f).unwrap_or_default();
        log_decision(&format!("[協作] 開頁前清掉協作工具本機快取（{}）", why.trim()));
    }
    builder
        .title("同事協作工具")
        .inner_size(1100.0, 800.0)
        // 獨立 WebView 無篡改猴，每次載入注入同一份守門員腳本。
        .initialization_script(COLLAB_GUARD_CONFIG_SCRIPT)
        .initialization_script(COLLAB_GUARD_SCRIPT)
        .initialization_script(COLLAB_ACTIVITY_SCRIPT)
        .on_page_load(|w, payload| {
            let st = w.state::<AppState>();
            let mut pg = lock_or_recover(&st.collab_page);
            match payload.event() {
                tauri::webview::PageLoadEvent::Started => pg.started += 1,
                tauri::webview::PageLoadEvent::Finished => pg.finished += 1,
            }
            pg.host = payload.url().host_str().unwrap_or_default().to_string();
        })
        .build()
        .map_err(|e| e.to_string())?;
    if let Some(f) = reset_file {
        if let Err(e) = std::fs::remove_file(&f) {
            log_decision(&format!(
                "[錯誤] 清快取旗標刪不掉，下次開協作視窗會再清一次：{e}"
            ));
        }
    }
    Ok(true)
}

/// 接收協作頁 `eval` 腳本透過 IPC 傳回的文字，並以請求編號配對防止錯亂。
#[tauri::command]
pub fn receive_scraped_text(
    window: tauri::Window,
    state: tauri::State<AppState>,
    text: Result<String, String>,
    id: Option<u64>,
) {
    if window.label() != COLLAB_WINDOW_LABEL {
        return;
    }
    // 診斷 ping 不得交給執行中的正式抓取請求。
    if matches!(&text, Ok(t) if t == "__PROBE_PING__") {
        return;
    }
    let mut slot = lock_or_recover(&state.scrape_reply);
    match slot.as_ref() {
        Some(pending) if Some(pending.id) == id => {}
        _ => return,
    }
    if let Some(pending) = slot.take() {
        let _ = pending.tx.send(text);
    }
}

/// 不依賴 IPC 通道的協作視窗連線診斷：透過 `location.hash` 回傳結果（Tauri 原生視窗標題不追蹤 `document.title`），並實測 `invoke` 權限。
#[tauri::command]
pub async fn diagnose_collab_bridge(
    window: tauri::Window,
    app: tauri::AppHandle,
) -> Result<String, String> {
    require_main_window(&window)?;
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗，請先點「開啟協作工具」。".to_string())?;

    let probe = r#"
    (function() {
      function report(s) { location.hash = 'PROBE-' + encodeURIComponent(s); }
      try {
        var hasT = !!(window.__TAURI__);
        var hasCore = !!(window.__TAURI__ && window.__TAURI__.core);
        var hasInvoke = !!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke);
        var n = document.querySelectorAll('.outline-list .outline-item-label').length;
        var base = 'tauri=' + hasT + ' invoke=' + hasInvoke + ' nodes=' + n;
        if (!hasInvoke) { report(base + ' | invoke 不存在'); return; }
        window.__TAURI__.core.invoke('receive_scraped_text', { text: { Ok: '__PROBE_PING__' } })
          .then(function() { report(base + ' | invoke 成功'); })
          .catch(function(e) { report(base + ' | invoke 被拒: ' + String(e)); });
      } catch (e) {
        report('同步錯誤: ' + String(e));
      }
    })();
    "#;
    let found = probe_collab_by_hash(&collab, probe, 100).await?;
    let env = collab_env_line(&app);
    match found {
        Some(t) => Ok(format!("{t}｜{env}")),
        None => Err(format!(
            "協作頁面沒有回應：注入的腳本 10 秒內沒有執行，通常是頁面忙碌（被這台的協作工具本機快取卡住），可以按「清除協作快取並重開」。{env}"
        )),
    }
}

#[tauri::command]
pub async fn collab_health(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗".to_string())?;
    let _turn = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        state.collab_turn.lock(),
    )
    .await
    .map_err(|_| "協作工具正忙，這次先不檢查".to_string())?;
    let body = r#"
      try {
        var text = ((document.body && document.body.innerText) || '').trim().length;
        report(JSON.stringify({ ready: document.readyState, text: text,
          editor: !!document.querySelector('.ql-editor'), guard: !!window.__collabGuard }));
      } catch (e) { report(JSON.stringify({ error: String(e) })); }
    "#;
    let probe = probe_collab_by_hash(&collab, body, 50).await?.map(|t| {
        serde_json::from_str::<serde_json::Value>(&t)
            .unwrap_or(serde_json::json!({ "error": t }))
    });
    let pg = lock_or_recover(&state.collab_page);
    Ok(serde_json::json!({
        "webview": webview_version_text(),
        "openedSecs": pg.opened_at.map(|t| t.elapsed().as_secs()),
        "started": pg.started,
        "finished": pg.finished,
        "host": pg.host,
        "probe": probe,
    }))
}

/// 寫入清除快取旗標並關閉協作視窗，讓前端重開時清除 IndexedDB。
#[tauri::command]
pub async fn collab_reset_cache(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    reason: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    let file = state_file("collab-cache-reset").ok_or("找不到 App 的資料夾")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    }
    std::fs::write(&file, &reason).map_err(|e| format!("寫不進 {}：{e}", file.display()))?;
    let _turn = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        state.collab_turn.lock(),
    )
    .await
    .map_err(|_| "協作工具正忙，等一下再試".to_string())?;
    if let Some(w) = app.get_webview_window(COLLAB_WINDOW_LABEL) {
        w.destroy()
            .map_err(|e| format!("關不掉協作工具視窗：{e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn collab_idle_seconds(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<CollabIdle, String> {
    require_main_window(&window)?;
    if app.get_webview_window(COLLAB_WINDOW_LABEL).is_none() {
        return Ok(CollabIdle::default());
    }
    let Ok(_turn) = state.collab_turn.try_lock() else {
        return Ok(CollabIdle::default());
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(3),
        eval_in_collab_locked(&app, &state, COLLAB_IDLE_SCRIPT),
    )
    .await
    {
        Ok(Ok(text)) => {
            let (idle, report) = split_idle_reply(&text);
            if let Some(line) = report.as_deref().map(auto_reload_log_line) {
                log_decision(&line);
            }
            Ok(idle)
        }
        _ => Ok(CollabIdle::default()),
    }
}
