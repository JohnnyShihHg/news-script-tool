//! 剪輯監看啟動／停止、App 存活心跳、系統通知與 `cutvideo` 串流協定。

use super::media::preview_root;
use super::{computer_name, cut_config, cut_root, inside_root, now_secs, read_json, read_json_object, safe_file_stem, valid_day};
use crate::{lock_or_recover, require_main_window, AppState};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::Manager;

/// 文稿工具與剪輯功能皆開啟時每 30 秒寫 `app-alive.json`，供監看判斷是否繼續轉預覽檔。
pub fn start_alive_beat(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        let cut = lock_or_recover(&app.state::<AppState>().config).cut.clone();
        if cut.enabled && !cut.root.trim().is_empty() {
            let path = Path::new(cut.root.trim()).join("app-alive.json");
            let body = serde_json::json!({
                "at": now_secs(),
                "host": computer_name(),
            });
            if let Err(e) = std::fs::write(&path, body.to_string()) {
                eprintln!("[剪輯] 寫不進 {}（預覽檔會暫停）：{e}", path.display());
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
}

/// 狀態檔超過此秒數未更新視同監看不在了，須與剪輯程式 `WATCH_FRESH_SECONDS` 一致。
const WATCH_FRESH_SECONDS: f64 = 60.0;

fn load_slug_review(root: &Path, day: &str, slug: &str) -> Option<serde_json::Value> {
    let dir = root.join("review").join(day);
    let direct = dir.join(format!("{}.json", safe_file_stem(slug)));
    if let Some(v) = read_json_object(&direct) {
        if v.get("slug").and_then(|s| s.as_str()) == Some(slug) {
            return Some(v);
        }
    }
    let entries = std::fs::read_dir(&dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(v) = read_json_object(&p) {
            if v.get("slug").and_then(|s| s.as_str()) == Some(slug) {
                return Some(v);
            }
        }
    }
    None
}

/// 唯讀過濾已停止搬移或已撤回確認的搬移告警，避免與背景 Python `deliver.Worker` 競態寫檔。
fn filter_active_deliver_alerts(root: &Path, raw: serde_json::Value) -> serde_json::Value {
    let Some(map) = raw.as_object() else {
        return serde_json::json!({});
    };
    let mut state_cache: HashMap<String, Option<serde_json::Value>> = HashMap::new();
    let mut filtered = serde_json::Map::new();
    for (key, item) in map {
        let (key_day, key_slug) = key.split_once('|').unwrap_or(("", ""));
        let day = item
            .get("day")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(key_day);
        let slug = item
            .get("slug")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(key_slug);
        if !slug.is_empty() && valid_day(day).is_ok() {
            let rev = load_slug_review(root, day, slug);
            if rev
                .as_ref()
                .and_then(|v| v.get("deliver"))
                .and_then(|s| s.as_str())
                == Some("stop")
            {
                continue;
            }
            let st_opt = state_cache
                .entry(day.to_string())
                .or_insert_with(|| read_json_object(&root.join("state").join(format!("{day}.json"))));
            if let Some(rec) = st_opt
                .as_ref()
                .and_then(|st| st.get(slug))
                .filter(|v| v.is_object())
            {
                let status_ok = rec.get("status").and_then(|s| s.as_str()) == Some("已剪輯");
                let has_output = rec
                    .get("output")
                    .and_then(|s| s.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let has_start = rec
                    .get("start")
                    .and_then(|v| v.as_f64())
                    .map(f64::is_finite)
                    .unwrap_or(false);
                let human = rec.get("check").and_then(|s| s.as_str()) == Some("人工");
                let right = rev
                    .as_ref()
                    .and_then(|v| v.get("verdict"))
                    .and_then(|s| s.as_str())
                    == Some("對");
                if !(status_ok && has_output && has_start && (human || right)) {
                    continue;
                }
            }
        }
        filtered.insert(key.clone(), item.clone());
    }
    serde_json::Value::Object(filtered)
}

#[cfg(test)]
fn app_version_from_conf() -> String {
    serde_json::from_str::<serde_json::Value>(include_str!("../../tauri.conf.json"))
        .ok()
        .and_then(|v| v.get("version").and_then(|s| s.as_str()).map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

pub(super) fn watch_view_with(
    root: &Path,
    now_secs: f64,
    expected_version: &str,
    local_host: &str,
) -> serde_json::Value {
    let status = read_json(&root.join("watch.json")).unwrap_or(serde_json::Value::Null);
    let beat = status.get("beat").and_then(|b| b.as_f64()).unwrap_or(0.0);
    let said_running = status.get("state").and_then(|s| s.as_str()) == Some("running");
    let running = said_running && now_secs - beat < WATCH_FRESH_SECONDS;
    let stopping = running && root.join("watch.stop").exists();
    let status_host = status
        .get("host")
        .and_then(|s| s.as_str())
        .unwrap_or_default();
    let same_host = !local_host.is_empty()
        && !status_host.is_empty()
        && status_host.eq_ignore_ascii_case(local_host);
    let watch_ver = status
        .get("version")
        .and_then(|s| s.as_str())
        .unwrap_or_default()
        .trim();
    let expected = expected_version.trim();
    let outdated = running && same_host && (watch_ver.is_empty() || (!expected.is_empty() && watch_ver != expected));
    let delivered_dir = root.join("delivered");
    let raw_alerts = read_json_object(&delivered_dir.join("alert.json"))
        .unwrap_or_else(|| serde_json::json!({}));
    let deliver_alerts = filter_active_deliver_alerts(root, raw_alerts);
    let delivering = read_json_object(&delivered_dir.join("active.json"))
        .unwrap_or(serde_json::Value::Null);
    serde_json::json!({
        "running": running,
        "stopping": stopping,
        "lost": said_running && !running,
        "same_host": same_host,
        "outdated": outdated,
        "expected_version": expected,
        "status": status,
        "deliver_alerts": deliver_alerts,
        "delivering": delivering,
    })
}

#[cfg(test)]
pub(super) fn watch_view(root: &Path, now_secs: f64) -> serde_json::Value {
    watch_view_with(root, now_secs, &app_version_from_conf(), &computer_name())
}

/// 透過 Windows 原生 WinRT Toast 提醒搬移異常／滿碟，標題與內文經環境變數與 XML 跳脫防注入。
#[tauri::command]
pub fn cut_notify(window: tauri::Window, title: String, body: String) -> Result<(), String> {
    require_main_window(&window)?;
    let title = title.trim().to_string();
    let body = body.trim().to_string();
    if title.is_empty() && body.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        std::thread::spawn(move || {
            if let Err(e) = send_windows_toast(&title, &body) {
                eprintln!("[剪輯] Windows 系統通知失敗：{e}");
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (&title, &body);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn send_windows_toast(title: &str, body: &str) -> Result<(), String> {
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$appId = 'tw.ebc.news-script-tool'
$regPath = "HKCU:\Software\Classes\AppUserModelId\$appId"
if (-not (Test-Path $regPath)) {
  New-Item -Path $regPath -Force | Out-Null
  New-ItemProperty -Path $regPath -Name 'DisplayName' -Value '新聞文稿整理工具' -PropertyType String -Force | Out-Null
}
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
[void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime]
$t = [System.Security.SecurityElement]::Escape($env:NST_TOAST_TITLE)
$b = [System.Security.SecurityElement]::Escape($env:NST_TOAST_BODY)
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml("<toast><visual><binding template=`"ToastGeneric`"><text>$t</text><text>$b</text></binding></visual></toast>")
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($appId).Show($toast)
"#;
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        SCRIPT,
    ])
    .env("NST_TOAST_TITLE", title)
    .env("NST_TOAST_BODY", body);
    crate::cutter::no_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("啟動 PowerShell 失敗：{e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(stderr.trim().to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn cut_watch_status(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    if !root.is_dir() {
        return Err(format!("找不到自動剪輯資料夾：{}", root.display()));
    }
    let expected = window.app_handle().package_info().version.to_string();
    Ok(watch_view_with(&root, now_secs(), &expected, &computer_name()))
}

#[tauri::command]
pub fn cut_watch_start(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    handoff: Option<bool>,
) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    let cfg = cut_config(&state);
    let expected = app.package_info().version.to_string();
    if watch_view_with(&root, now_secs(), &expected, &computer_name())["running"] == true {
        return Err("自動剪輯已經在跑".into());
    }
    // 清掉舊停止旗標，避免一啟動就誤顯「停止中」。
    let flag = root.join("watch.stop");
    if flag.exists() {
        std::fs::remove_file(&flag)
            .map_err(|e| format!("清不掉舊的停止旗標 {}：{e}", flag.display()))?;
    }
    let handoff_flag = root.join("watch.handoff");
    if handoff == Some(true) {
        std::fs::write(&handoff_flag, "1")
            .map_err(|e| format!("寫不進平滑重啟旗標 {}：{e}", handoff_flag.display()))?;
    } else if handoff_flag.exists() {
        let _ = std::fs::remove_file(&handoff_flag);
    }
    let cutter = crate::cutter::resolve(&app, &cfg)?;
    let script = cutter.dir.join("run_watch.cmd");
    if !script.is_file() {
        return Err(format!(
            "找不到 {}（設定 → 剪輯 → 剪輯程式資料夾）",
            script.display()
        ));
    }
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.current_dir(&cutter.dir)
        .envs(cutter.env.iter().map(|(k, v)| (*k, v.as_str())));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // cmd /c 遇到兩個以上引號會剝掉最外面那對，外層再包雙引號以保護路徑空白。
        cmd.raw_arg(format!(
            "/c \"\"{}\" \"{}\"\"",
            script.display(),
            cutter.python.display()
        ));
        // 不開黑窗並獨立 process group，App 關閉時不會連帶終止監看行程。
        cmd.creation_flags(crate::cutter::CREATE_NO_WINDOW | 0x0000_0200);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("啟動自動剪輯失敗：{e}"))
}

#[tauri::command]
pub fn cut_watch_stop(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    reason: Option<String>,
) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    let flag = root.join("watch.stop");
    let by = computer_name();
    let at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let extra = reason.unwrap_or_default();
    let content = if extra.trim().is_empty() {
        format!("{by} {at}")
    } else {
        format!("{by} {at} {}", extra.trim())
    };
    std::fs::write(&flag, content)
        .map_err(|e| format!("寫不進停止旗標 {}：{e}", flag.display()))
}

// --- 播放：cutvideo 協定 ----------------------------------------------------------------

/// 嚴格 UTF-8 解碼，非法 `%ZZ` 回 `None` 讓 `cutvideo` 回 400。
pub(super) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `bytes=a-b` / `bytes=a-` / `bytes=-n` → 含頭含尾的 (start, end)。超出檔尾或看不懂回 None。
pub(super) fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header
        .trim()
        .strip_prefix("bytes=")?
        .split(',')
        .next()?
        .trim();
    let (a, b) = spec.split_once('-')?;
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (len.saturating_sub(n), len.checked_sub(1)?)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() {
            len.checked_sub(1)?
        } else {
            b.parse::<u64>().ok()?.min(len.checked_sub(1)?)
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
}

const CHUNK: u64 = 4 * 1024 * 1024;

type Resp = tauri::http::Response<Vec<u8>>;

fn plain(status: u16, msg: &str) -> Resp {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(msg.as_bytes().to_vec())
        .unwrap_or_default()
}

/// 成品資料夾僅放行 `.mp4`，預覽資料夾放行 `.mp4`/`.jpg`/`.png`。
pub(super) fn serve_video(root: &Path, previews: &Path, uri_path: &str, range: Option<&str>) -> Resp {
    use std::io::{Read, Seek, SeekFrom};
    let Some(raw) = percent_decode(uri_path.trim_start_matches('/')) else {
        return plain(400, "路徑格式錯誤");
    };
    let path = PathBuf::from(&raw);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (mime, allowed): (&str, &[&Path]) = match ext.as_str() {
        "mp4" => ("video/mp4", &[root, previews]),
        "jpg" => ("image/jpeg", &[previews]),
        "png" => ("image/png", &[previews]),
        _ => return plain(403, "只能播 mp4、看縮圖"),
    };
    // 圖片一律整張回 200（WebView2 `<img>` 收到 206 會顯示空白）。
    let range = if mime.starts_with("image/") {
        None
    } else {
        range
    };
    let whole = mime.starts_with("image/");
    let Some(path) = allowed.iter().find_map(|r| inside_root(r, &path).ok()) else {
        return plain(404, &format!("不在自動剪輯或預覽資料夾裡：{raw}"));
    };
    let mut f = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => return plain(404, &e.to_string()),
    };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(e) => return plain(500, &e.to_string()),
    };
    let (start, end, partial) = match range {
        Some(h) => match parse_range(h, len) {
            Some((s, e)) => (s, e.min(s + CHUNK - 1), true),
            None => {
                return tauri::http::Response::builder()
                    .status(416)
                    .header("Content-Range", format!("bytes */{len}"))
                    .body(Vec::new())
                    .unwrap_or_default()
            }
        },
        None if len == 0 => (0, 0, false),
        None if whole => (0, len - 1, false),
        None => (0, (CHUNK - 1).min(len - 1), true),
    };
    let mut buf = vec![
        0u8;
        if len == 0 {
            0
        } else {
            (end - start + 1) as usize
        }
    ];
    if let Err(e) = f
        .seek(SeekFrom::Start(start))
        .and_then(|_| f.read_exact(&mut buf))
    {
        return plain(500, &e.to_string());
    }
    let mut b = tauri::http::Response::builder()
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", buf.len().to_string());
    b = if partial {
        b.status(206)
            .header("Content-Range", format!("bytes {start}-{end}/{len}"))
    } else {
        b.status(200)
    };
    b.body(buf).unwrap_or_default()
}

/// 自訂 `cutvideo` 協定只服務 `"main"` 視窗（協作視窗載遠端 origin，不可放行）。
pub fn video_protocol<R: tauri::Runtime>(
    ctx: tauri::UriSchemeContext<'_, R>,
    req: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    if ctx.webview_label() != "main" {
        responder.respond(plain(403, "此操作僅限主視窗呼叫"));
        return;
    }
    let state = ctx.app_handle().state::<AppState>();
    let root = cut_root(&state);
    let previews = preview_root(&cut_config(&state));
    let uri_path = req.uri().path().to_string();
    let range = req
        .headers()
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(serve_video(&root, &previews, &uri_path, range.as_deref()))
    });
}
