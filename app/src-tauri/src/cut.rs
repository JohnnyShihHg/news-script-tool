//! 剪輯頁：讀自動剪輯程式（news-cut，另一個專案）的狀態檔、寫人工確認、播成品。
//!
//! 檔案介面（見 剪輯頁_規格.md §3）：
//! - `root\state\YYYYMMDD.json`：剪輯程式寫，這裡只讀。
//! - `root\review\YYYYMMDD\<slug>.json`：這裡寫 `{slug, verdict, by, at}`，剪輯程式讀來算正確率。
//! - 成品 mp4 用自訂協定 `cutvideo` 給 `<video>` 播，只放行 root 底下的 .mp4、只給主視窗。

use super::{lock_or_recover, require_main_window, AppState};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};

fn cut_root(state: &AppState) -> PathBuf {
    PathBuf::from(lock_or_recover(&state.config).cut.root.trim())
}

/// 只收 8 位數字，避免拼出 root 以外的路徑。
fn valid_day(day: &str) -> Result<&str, String> {
    if day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()) {
        Ok(day)
    } else {
        Err(format!("日期格式不對：{day}"))
    }
}

/// slug 當檔名：Windows 不准的字元和控制字元換成底線，前後的點和空白去掉。
fn safe_file_stem(slug: &str) -> String {
    let s: String = slug
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

fn read_json(path: &Path) -> Result<serde_json::Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{} 格式錯誤：{e}", path.display()))
}

fn load_day(root: &Path, day: &str) -> Result<serde_json::Value, String> {
    if !root.is_dir() {
        return Err(format!("找不到自動剪輯資料夾：{}", root.display()));
    }
    let state_path = root.join("state").join(format!("{day}.json"));
    let state = if state_path.exists() {
        read_json(&state_path)?
    } else {
        serde_json::Value::Null
    };
    let mut reviews = serde_json::Map::new();
    let dir = root.join("review").join(day);
    if dir.is_dir() {
        for entry in
            std::fs::read_dir(&dir).map_err(|e| format!("讀不到 {}：{e}", dir.display()))?
        {
            let p = entry.map_err(|e| e.to_string())?.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            // 寫到一半的檔（剪輯程式那邊不會，但保險）讀不到就跳過，下一輪再讀。
            if let Ok(v) = read_json(&p) {
                if let Some(slug) = v.get("slug").and_then(|s| s.as_str()) {
                    reviews.insert(slug.to_string(), v.clone());
                }
            }
        }
    }
    let (pending, results) = load_requests(root, day);
    let delivered_dir = root.join("delivered");
    let delivered = read_json(&delivered_dir.join(format!("{day}.json")))
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let delivering = read_json(&delivered_dir.join("active.json"))
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or(serde_json::Value::Null);
    let deliver_enabled = read_json(&root.join("config.json"))
        .ok()
        .and_then(|v| v.get("deliver_root").and_then(|s| s.as_str()).map(|s| !s.trim().is_empty()))
        .unwrap_or(false);
    Ok(serde_json::json!({
        "root": root.display().to_string(), "state": state, "reviews": reviews,
        "pending": pending, "results": results,
        "delivered": delivered, "delivering": delivering, "deliver_enabled": deliver_enabled,
    }))
}

/// verdict 是空字串 = 撤回人工確認（刪掉那個檔）。
fn save_review(
    root: &Path,
    day: &str,
    slug: &str,
    verdict: &str,
    by: &str,
    at: &str,
) -> Result<(), String> {
    if !matches!(verdict, "對" | "重剪" | "") {
        return Err(format!("不認得的確認結果：{verdict}"));
    }
    if slug.trim().is_empty() {
        return Err("slug 是空的".into());
    }
    let dir = root.join("review").join(day);
    let path = dir.join(format!("{}.json", safe_file_stem(slug)));
    if verdict.is_empty() {
        let res = match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("刪不掉 {}：{e}", path.display())),
        };
        if res.is_ok() {
            wake_deliver(root);
        }
        return res;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    let body = serde_json::json!({ "slug": slug, "verdict": verdict, "by": by, "at": at });
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("寫入 {} 失敗：{e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    wake_deliver(root);
    Ok(())
}

/// 通知背景自動剪輯程式提早醒來處理剛變更的審查／搬移（不擋主流程）。
fn wake_deliver(root: &Path) {
    let dir = root.join("delivered");
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join(".wake"), "1");
    }
}

/// 路徑要真的存在、在 root 底下（解開 `..` 和捷徑之後），才放行。
fn inside_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| format!("找不到自動剪輯資料夾 {}：{e}", root.display()))?;
    let p = std::fs::canonicalize(path).map_err(|e| format!("找不到 {}：{e}", path.display()))?;
    if p.starts_with(&root) {
        Ok(p)
    } else {
        Err(format!("不在自動剪輯資料夾裡：{}", path.display()))
    }
}

#[tauri::command]
pub fn cut_load_day(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    load_day(&cut_root(&state), valid_day(&day)?)
}

#[tauri::command]
pub fn cut_save_review(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    slug: String,
    verdict: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    let by = std::env::var("COMPUTERNAME").unwrap_or_default();
    let at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    save_review(
        &cut_root(&state),
        valid_day(&day)?,
        &slug,
        &verdict,
        &by,
        &at,
    )
}

/// 解析「開資料夾」要打開的目標：
/// - 傳入的檔案或資料夾存在且在 root 內 → 直接選取／開啟它；
/// - 傳入的路徑指向已存在的 root 外部位置 → 拒絕；
/// - 成品檔案還沒出來或已被搬走 → 往上找第一個存在且在 root 內的父資料夾（例如 `MMDD\1600`），
///   都找不到才退回 root。
fn resolve_reveal_target(root: &Path, path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return inside_root(root, root);
    }
    let req = Path::new(trimmed);
    if req.exists() {
        return inside_root(root, req);
    }
    let mut cur = req.parent();
    while let Some(dir) = cur {
        if dir.exists() {
            if let Ok(p) = inside_root(root, dir) {
                return Ok(p);
            }
            break;
        }
        cur = dir.parent();
    }
    inside_root(root, root)
}

/// 組給 Windows `explorer.exe` 的原始參數（搭配 `CommandExt::raw_arg`）：
/// Rust 的 `Command::arg("/select,E:\...\a b.mp4")` 遇到空白會把整個參數包成 `"/select,..."`，
/// explorer 認不得引號裡的 `/select,` 就會退回單純開檔案總管；必須把 `/select,` 留在引號外、
/// 只把路徑包在引號內：`/select,"E:\...\a b.mp4"`（同時保護空白與逗號）。
fn explorer_reveal_arg(shown: &str, is_file: bool) -> String {
    let clean = shown.replace('"', "").replace('/', "\\");
    if is_file {
        format!("/select,\"{clean}\"")
    } else {
        format!("\"{clean}\"")
    }
}

#[tauri::command]
pub fn cut_reveal(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    let p = resolve_reveal_target(&root, &path)?;
    // canonicalize 在 Windows 會加 \\?\ 或 \\?\UNC\ 前綴，explorer 不認得；沿用 cutter::plain_path 正確還原。
    let shown = crate::cutter::plain_path(p.clone()).display().to_string();
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(explorer_reveal_arg(&shown, p.is_file()));
    }
    #[cfg(not(windows))]
    {
        if p.is_file() {
            cmd.arg(format!("/select,{shown}"));
        } else {
            cmd.arg(shown);
        }
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("開啟資料夾失敗：{e}"))
}

// --- 重剪需求（§3.2）---------------------------------------------------------------------

/// `requests\YYYYMMDD\` 裡還沒處理的（剪輯程式處理完會搬進 `done\`），和 `done\` 裡每則最新的結果。
/// 兩樣都從檔案讀，所以重開 App 也接得回「出片中」。
fn load_requests(
    root: &Path,
    day: &str,
) -> (
    Vec<serde_json::Value>,
    serde_json::Map<String, serde_json::Value>,
) {
    let dir = root.join("requests").join(day);
    let mut pending = Vec::new();
    let mut results = serde_json::Map::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return (pending, results);
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if !name.ends_with(".json")
            || name.ends_with(".wait.json")
            || name.ends_with(".result.json")
        {
            continue;
        }
        let Ok(mut v) = read_json(&p) else { continue };
        let wait = p.with_file_name(name.replace(".json", ".wait.json"));
        if let (Some(o), Ok(w)) = (v.as_object_mut(), read_json(&wait)) {
            o.insert(
                "waiting".into(),
                w.get("waiting").cloned().unwrap_or_default(),
            );
        }
        if let Some(o) = v.as_object_mut() {
            o.insert("file".into(), name.into());
        }
        pending.push(v);
    }
    let Ok(done) = std::fs::read_dir(dir.join("done")) else {
        return (pending, results);
    };
    for entry in done.flatten() {
        let p = entry.path();
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let Some(stem) = name.strip_suffix(".result.json") else {
            continue;
        };
        let (Ok(result), Ok(req)) = (
            read_json(&p),
            read_json(&p.with_file_name(format!("{stem}.json"))),
        ) else {
            continue;
        };
        let Some(slug) = req.get("slug").and_then(|s| s.as_str()).map(str::to_string) else {
            continue;
        };
        let at = req
            .get("at")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string();
        let newer = results
            .get(&slug)
            .and_then(|old| {
                old.get("request")?
                    .get("at")?
                    .as_str()
                    .map(|a| a < at.as_str())
            })
            .unwrap_or(true);
        if newer {
            results.insert(
                slug,
                serde_json::json!({ "file": name, "request": req, "result": result }),
            );
        }
    }
    (pending, results)
}

/// 誰、什麼時候送的：`at` 給人看，`stamp` 進檔名（同一則送兩次也不會撞名）。
struct Sender {
    by: String,
    at: String,
    stamp: String,
}

fn write_request(
    root: &Path,
    day: &str,
    slug: &str,
    start: f64,
    frames: u32,
    who: &Sender,
) -> Result<String, String> {
    if slug.trim().is_empty() {
        return Err("slug 是空的".into());
    }
    if !start.is_finite() || !(90..=26_973).contains(&frames) {
        return Err(format!("起點或格數不合理（{frames} 格）"));
    }
    let end = start + f64::from(frames) * FRAME;
    let dir = root.join("requests").join(day);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    let name = format!("{}__{}.json", safe_file_stem(slug), who.stamp);
    let path = dir.join(&name);
    let body = serde_json::json!({
        "slug": slug, "start": (start * 1e6).round() / 1e6, "frames": frames, "end": (end * 1e3).round() / 1e3,
        "by": who.by, "at": who.at, "note": "",
    });
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("寫入 {} 失敗：{e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    Ok(name)
}

#[tauri::command]
pub fn cut_request(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    slug: String,
    start: f64,
    frames: u32,
) -> Result<String, String> {
    require_main_window(&window)?;
    let now = chrono::Local::now();
    let who = Sender {
        by: std::env::var("COMPUTERNAME").unwrap_or_default(),
        at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        stamp: now.format("%Y%m%d-%H%M%S").to_string(),
    };
    write_request(
        &cut_root(&state),
        valid_day(&day)?,
        &slug,
        start,
        frames,
        &who,
    )
}

// --- 預覽片段、縮圖（§3.4、§5.3）：呼叫剪輯程式，ch04 怎麼接檔只在那邊算 -------------------

/// ch04 一格（29.97）。跟剪輯程式 `recording.FRAME` 同一個數。
const FRAME: f64 = 1001.0 / 30000.0;

/// 預覽資料夾留幾個檔（每則：片段、波形、縮圖資料夾、兩個結果檔）；片段 100 秒約 30 MB，更舊的刪掉。
/// 12/09 從 12 加到 80：做過的預覽要能重用（約最近 15 則），跳到別則再回來不用重做。
const KEEP_PREVIEWS: usize = 120;

/// 預覽／縮圖的檔名：同一天、同一段範圍（到毫秒）、同樣張數＝同一個名字，做過就重用（12/09）。
/// 以前每次用新號碼，回到看過的那則也要重新從 ch04 做一次（跨檔時 30 幾秒）。
fn media_name(kind: &str, day: &str, from: f64, to: f64, count: u32) -> String {
    let ms = |t: f64| (t * 1000.0).round() as i64;
    format!("{kind}{day}_{}_{}_{count}", ms(from), ms(to))
}

/// 做過的結果（`memo`，剪輯程式回的 JSON）和它的檔案（`file`）都還在就直接用；順便更新時間，
/// 剛用過的不會被 `trim_previews` 當成舊的刪掉。
fn reuse_media(memo: &Path, file: &Path) -> Option<serde_json::Value> {
    if !file.exists() {
        return None;
    }
    let v = read_json(memo).ok()?;
    let now = std::time::SystemTime::now();
    for p in [memo, file] {
        let touched = std::fs::File::options().write(true).open(p).and_then(|f| f.set_modified(now));
        if let Err(e) = touched {
            // 資料夾開不了寫入（縮圖）就算了：只影響多久後被清掉
            if !p.is_dir() {
                eprintln!("[剪輯] 預覽檔更新時間失敗：{}：{e}", p.display());
            }
        }
    }
    Some(v)
}

fn remember_media(memo: &Path, v: &serde_json::Value) {
    if let Err(e) = std::fs::write(memo, v.to_string()) {
        eprintln!("[剪輯] 預覽結果存不下來（下次會重做）：{}：{e}", memo.display());
    }
}

fn preview_root(cfg: &news_script_core::config::CutConfig) -> PathBuf {
    let set = cfg.preview_dir.trim();
    if set.is_empty() {
        std::env::temp_dir().join("news-cut-preview")
    } else {
        PathBuf::from(set)
    }
}

/// 頁面給的名字只收英數、底線、減號，拼不出別的路徑。
fn valid_name(name: &str) -> Result<&str, String> {
    if !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(name)
    } else {
        Err(format!("預覽名稱不合規則：{name}"))
    }
}

fn iso_day(day: &str) -> String {
    format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..])
}

/// 最新的 `keep` 個留著，其他 mp4 和縮圖資料夾刪掉。刪不掉（正在播）就下次再刪。
fn trim_previews(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.0));
    for (_, p) in items.into_iter().skip(keep) {
        let gone = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        if let Err(e) = gone {
            eprintln!("[剪輯] 預覽舊檔刪不掉，下次再試：{}：{e}", p.display());
        }
    }
}

/// 剪輯程式每個指令印一行 JSON；取最後一行。
fn last_json_line(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
}

/// 跑剪輯程式一個指令，回它最後一行 JSON（不管 ok 是真是假）。
fn run_news_cut_raw(cutter: &crate::cutter::Cutter, args: &[String]) -> Result<serde_json::Value, String> {
    let out = cutter.command(args).output().map_err(|e| {
        format!(
            "叫不起剪輯程式（{} -m news_cut，在 {}）：{e}（設定 → 剪輯）",
            cutter.python.display(),
            cutter.dir.display()
        )
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    match last_json_line(&stdout) {
        Some(v) => Ok(v),
        None => {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" / ");
            Err(format!("剪輯程式沒有回結果：{tail}"))
        }
    }
}

fn run_news_cut(cutter: &crate::cutter::Cutter, args: &[String]) -> Result<serde_json::Value, String> {
    let v = run_news_cut_raw(cutter, args)?;
    if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
        Ok(v)
    } else {
        Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("剪輯程式回報失敗").to_string())
    }
}

/// 這台能不能跑自動剪輯（剪輯程式 `check`）：`{ok, items: [{name, ok, need, detail}]}`。
/// 剪輯頁按「啟動」前先問；`ok` 是假就不啟動，把缺的列給使用者看。
#[tauri::command]
pub async fn cut_check(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let cutter = crate::cutter::resolve(&app, &cut_config(&state))?;
    let dir = cutter.dir.display().to_string();
    tauri::async_runtime::spawn_blocking(move || run_news_cut_raw(&cutter, &["check".to_string()]))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| old_cutter_hint(&e, &dir))
}

/// 設定指到舊版剪輯程式（沒有 check／evening 指令）：argparse 的英文錯誤看不懂，換成要怎麼做（0.4.4 實際遇到）。
fn old_cutter_hint(err: &str, dir: &str) -> String {
    if err.contains("invalid choice: 'check'") || err.contains("invalid choice: 'evening'") {
        format!("剪輯程式資料夾是舊版（{dir}）：請到設定 → 剪輯，把「剪輯程式資料夾」清空，改用 App 內附的剪輯程式")
    } else {
        err.to_string()
    }
}

fn valid_iso_day(day: &str) -> Result<String, String> {
    let s = day.trim();
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map(|d| d.format("%Y-%m-%d").to_string())
        .map_err(|_| format!("日期格式不對：{day}"))
}

/// 晚報含主播自動串剪 + Gemini 挑封面（0.4.26）：把 App 的設定與 Gemini API key 帶給 `news_cut evening`，
/// 進度逐行透過 `evening-cut-progress` 事件送回主視窗，最後回傳 `{ok, date, output_dir, groups}`。
#[tauri::command]
pub async fn cut_evening(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    date: String,
) -> Result<serde_json::Value, String> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    require_main_window(&window)?;
    let iso = valid_iso_day(&date)?;
    let cfg = cut_config(&state);
    let mut cutter = crate::cutter::resolve(&app, &cfg)?;
    if let Some(key) = super::resolve_api_key() {
        cutter.env.push(("NEWS_CUT_GEMINI_KEY", key));
    }
    let dir = cutter.dir.display().to_string();
    let args = vec!["evening".to_string(), iso];
    let win = window.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut child = cutter
            .command(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("跑不動剪輯程式（{}）：{e}", cutter.python.display()))?;
        let stdout = child.stdout.take().ok_or("讀不到剪輯程式的標準輸出")?;
        let stderr = child.stderr.take().ok_or("讀不到剪輯程式的錯誤輸出")?;
        let err_handle = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut BufReader::new(stderr), &mut s);
            s
        });
        let mut last_json: Option<serde_json::Value> = None;
        let mut tail_lines: Vec<String> = Vec::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('{') {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    last_json = Some(v);
                    continue;
                }
            }
            if let Err(e) = win.emit("evening-cut-progress", trimmed.to_string()) {
                eprintln!("[晚報剪輯] 進度送不出去：{e}");
            }
            tail_lines.push(trimmed.to_string());
            if tail_lines.len() > 5 {
                tail_lines.remove(0);
            }
        }
        let status = child.wait().map_err(|e| format!("等待剪輯程式失敗：{e}"))?;
        let stderr_text = err_handle.join().unwrap_or_default();
        if let Some(v) = last_json {
            if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
                return Ok(v);
            }
            let msg = v
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("晚報剪輯回報失敗");
            return Err(msg.to_string());
        }
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_string()
        } else if !tail_lines.is_empty() {
            tail_lines.join(" / ")
        } else {
            format!("結束碼 {:?}", status.code())
        };
        Err(format!("晚報剪輯沒有回結果：{detail}"))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| old_cutter_hint(&e, &dir))
}

fn cut_config(state: &AppState) -> news_script_core::config::CutConfig {
    lock_or_recover(&state.config).cut.clone()
}

/// ch04 [from, to] 的小預覽片段（全關鍵格、含聲音）。回 `{out, start, frames, frame}`：
/// 片段第 i 格 = start + i × frame（§4.4.1）。
#[tauri::command]
pub async fn cut_preview(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    from: f64,
    to: f64,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let cfg = cut_config(&state);
    let name = media_name("pv", valid_day(&day)?, from, to, 0);
    let dir = preview_root(&cfg);
    let out = dir.join(format!("{}.mp4", valid_name(&name)?));
    let memo = dir.join(format!("{name}.json"));
    if let Some(v) = reuse_media(&memo, &out) {
        return Ok(v);
    }
    let cutter = crate::cutter::resolve(window.app_handle(), &cfg)?;
    let day = iso_day(valid_day(&day)?);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    let args = vec![
        "preview".into(),
        "--day".into(),
        day,
        "--from".into(),
        format!("{from:.6}"),
        "--to".into(),
        format!("{to:.6}"),
        "--out".into(),
        out.display().to_string(),
        // 鏡頭切點、波形另外用 cut_marks 做：片段先回來先播（12/09，預覽檔剪接只要 0.5 秒，切點要 1–2 秒）
        "--no-marks".into(),
    ];
    tauri::async_runtime::spawn_blocking(move || {
        trim_previews(&dir, KEEP_PREVIEWS);
        let v = run_news_cut(&cutter, &args)?;
        remember_media(&memo, &v);
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 預覽片段的鏡頭切點和聲音波形：`{cuts: [片段格號], wave: png 路徑}`（12/09 從 cut_preview 拆出來）。
/// 只收預覽資料夾裡、cut_preview 做出來的 mp4；做過就重用。
#[tauri::command]
pub async fn cut_marks(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    clip: String,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let cfg = cut_config(&state);
    let dir = preview_root(&cfg);
    let clip = PathBuf::from(clip);
    let name = clip
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|_| clip.parent() == Some(dir.as_path()) && clip.extension().is_some_and(|e| e == "mp4"))
        .ok_or_else(|| format!("不是預覽片段：{}", clip.display()))?;
    let name = valid_name(name)?.to_string();
    let memo = dir.join(format!("{name}.marks.json"));
    if let Some(v) = reuse_media(&memo, &clip) {
        return Ok(v);
    }
    let cutter = crate::cutter::resolve(window.app_handle(), &cfg)?;
    let args = vec!["marks".into(), "--clip".into(), clip.display().to_string()];
    tauri::async_runtime::spawn_blocking(move || {
        let v = run_news_cut(&cutter, &args)?;
        remember_media(&memo, &v);
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 文稿工具開著、剪輯功能開著：每 30 秒寫一次 `root\app-alive.json`（12/09）。監看看它決定要不要
/// 轉預覽檔（剪輯程式 proxy.py：使用者定「有開文稿工具和剪輯功能才轉」）。
pub fn start_alive_beat(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        let cut = lock_or_recover(&app.state::<AppState>().config).cut.clone();
        if cut.enabled && !cut.root.trim().is_empty() {
            let path = Path::new(cut.root.trim()).join("app-alive.json");
            let body = serde_json::json!({
                "at": now_secs(),
                "host": std::env::var("COMPUTERNAME").unwrap_or_default(),
            });
            if let Err(e) = std::fs::write(&path, body.to_string()) {
                eprintln!("[剪輯] 寫不進 {}（預覽檔會暫停）：{e}", path.display());
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
}

/// ch04 [from, to] 平均取 `count` 張縮圖。回 `{items: [{file, t, frame}], dir}`。
#[tauri::command]
pub async fn cut_thumbs(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    from: f64,
    to: f64,
    count: u32,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let cfg = cut_config(&state);
    let count = count.clamp(1, 60);
    let name = media_name("th", valid_day(&day)?, from, to, count);
    let dir = preview_root(&cfg);
    let out = dir.join(valid_name(&name)?);
    let memo = dir.join(format!("{name}.json"));
    if let Some(v) = reuse_media(&memo, &out) {
        return Ok(v);
    }
    let cutter = crate::cutter::resolve(window.app_handle(), &cfg)?;
    let day = iso_day(valid_day(&day)?);
    let args = vec![
        "thumbs".into(),
        "--day".into(),
        day,
        "--from".into(),
        format!("{from:.6}"),
        "--to".into(),
        format!("{to:.6}"),
        "--count".into(),
        count.to_string(),
        "--out".into(),
        out.display().to_string(),
    ];
    tauri::async_runtime::spawn_blocking(move || {
        let mut v = run_news_cut(&cutter, &args)?;
        if let Some(o) = v.as_object_mut() {
            o.insert("dir".into(), out.display().to_string().into());
        }
        remember_media(&memo, &v);
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

// --- 自動剪輯監看的啟動／停止 -----------------------------------------------------------
// 監看（python -m news_cut watch，由剪輯程式資料夾的 run_watch.cmd 帶起來）每 15 秒寫 root\watch.json；
// 這裡只讀它判斷在不在跑。停止＝放 root\watch.stop，監看做完這一輪就自己結束（不會停在出片做一半）。

/// 狀態檔超過這麼久沒更新＝監看已經不在了（當掉、被結束、關機）。跟剪輯程式 WATCH_FRESH_SECONDS 一樣。
const WATCH_FRESH_SECONDS: f64 = 60.0;

fn watch_view(root: &Path, now_secs: f64) -> serde_json::Value {
    let status = read_json(&root.join("watch.json")).unwrap_or(serde_json::Value::Null);
    let beat = status.get("beat").and_then(|b| b.as_f64()).unwrap_or(0.0);
    let said_running = status.get("state").and_then(|s| s.as_str()) == Some("running");
    let running = said_running && now_secs - beat < WATCH_FRESH_SECONDS;
    let stopping = running && root.join("watch.stop").exists();
    let delivered_dir = root.join("delivered");
    let deliver_alerts = read_json(&delivered_dir.join("alert.json"))
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let delivering = read_json(&delivered_dir.join("active.json"))
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or(serde_json::Value::Null);
    serde_json::json!({
        "running": running,
        "stopping": stopping,
        // 說在跑但很久沒更新：多半是當掉或被直接結束，畫面提示一下
        "lost": said_running && !running,
        "status": status,
        "deliver_alerts": deliver_alerts,
        "delivering": delivering,
    })
}

/// 透過 Windows 原生 WinRT Toast Notification（右下角系統通知＋通知中心）提醒搬移異常／滿碟，
/// 僅限主視窗呼叫；標題與內文透過環境變數傳入並跳脫 XML，避免任何命令注入風險。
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
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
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
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            SCRIPT,
        ])
        .env("NST_TOAST_TITLE", title)
        .env("NST_TOAST_BODY", body)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("啟動 PowerShell 失敗：{e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(stderr.trim().to_string());
    }
    Ok(())
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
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
    Ok(watch_view(&root, now_secs()))
}

#[tauri::command]
pub fn cut_watch_start(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    let cfg = cut_config(&state);
    if watch_view(&root, now_secs())["running"] == true {
        return Err("自動剪輯已經在跑".into());
    }
    // 上次按的停止沒被處理（監看已經不在了）：先清掉，畫面才不會一啟動就顯示「停止中」。剪輯程式開頭也會清。
    let flag = root.join("watch.stop");
    if flag.exists() {
        std::fs::remove_file(&flag)
            .map_err(|e| format!("清不掉舊的停止旗標 {}：{e}", flag.display()))?;
    }
    let cutter = crate::cutter::resolve(&app, &cfg)?;
    let script = cutter.dir.join("run_watch.cmd");
    if !script.is_file() {
        return Err(format!(
            "找不到 {}（設定 → 剪輯 → 剪輯程式資料夾）",
            script.display()
        ));
    }
    // run_watch.cmd 的 %1＝python.exe；位址用環境變數帶（cutter.rs）。桌面舊版的 run_watch.cmd 不看 %1。
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.current_dir(&cutter.dir)
        .envs(cutter.env.iter().map(|(k, v)| (*k, v.as_str())));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // cmd /c 遇到兩個以上引號會拿掉最外面那對：整串再包一層，路徑有空白也不會壞
        cmd.raw_arg(format!(
            "/c \"\"{}\" \"{}\"\"",
            script.display(),
            cutter.python.display()
        ));
        // 不開黑窗；自己一個 process group，App 關掉或按 Ctrl+C 都不會帶走它
        cmd.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("啟動自動剪輯失敗：{e}"))
}

#[tauri::command]
pub fn cut_watch_stop(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    let flag = root.join("watch.stop");
    let by = std::env::var("COMPUTERNAME").unwrap_or_default();
    let at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    std::fs::write(&flag, format!("{by} {at}"))
        .map_err(|e| format!("寫不進停止旗標 {}：{e}", flag.display()))
}

// --- 播放：cutvideo 協定 ----------------------------------------------------------------

fn percent_decode(s: &str) -> Option<String> {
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
fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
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

/// 一次最多回這麼多；瀏覽器會自己接著要下一段。
const CHUNK: u64 = 4 * 1024 * 1024;

type Resp = tauri::http::Response<Vec<u8>>;

fn plain(status: u16, msg: &str) -> Resp {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(msg.as_bytes().to_vec())
        .unwrap_or_default()
}

/// 成品（自動剪輯資料夾）只放 mp4；預覽資料夾另外放縮圖 jpg。
fn serve_video(root: &Path, previews: &Path, uri_path: &str, range: Option<&str>) -> Resp {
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
    // 圖片一律整張回 200：<img> 沒要分段卻收到 206，WebView2 只顯示得出前幾張（0.4.1 實際看到）。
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

/// 給 `register_asynchronous_uri_scheme_protocol("cutvideo", ...)`。協作視窗載的是別人的網頁，
/// 自訂協定對所有 webview 都有效，所以這裡也要擋：只服務主視窗。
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("nst-cut-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn old_cutter_without_check_says_to_clear_the_setting() {
        let argparse = "剪輯程式沒有回結果：usage: news_cut [-h] {run,days,watch} ... / news_cut: error: \
                        argument cmd: invalid choice: 'check' (choose from 'run', 'days', 'watch')";
        let hint = old_cutter_hint(argparse, r"D:\old-cut");
        assert!(hint.contains("舊版") && hint.contains(r"D:\old-cut") && hint.contains("清空"), "{hint}");
        assert_eq!(old_cutter_hint("ffmpeg 找不到", "x"), "ffmpeg 找不到");
    }

    #[test]
    fn day_must_be_eight_digits() {
        assert!(valid_day("20991231").is_ok());
        for bad in ["2099123", "..\\x1234", "2099-12-31", ""] {
            assert!(valid_day(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slug_becomes_a_safe_file_name() {
        assert_eq!(safe_file_stem("測試／新聞A"), "測試／新聞A");
        assert_eq!(
            safe_file_stem(r#"a/b\c:d*e?f"g<h>i|j"#),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(safe_file_stem(" ..x.. "), "x");
        assert_eq!(safe_file_stem("..."), "_");
    }

    #[test]
    fn review_round_trips_and_can_be_withdrawn() {
        let root = temp_root("review");
        save_review(
            &root,
            "20991231",
            "假新聞A",
            "對",
            "PC1",
            "2099-12-31T07:00:00",
        )
        .unwrap();
        save_review(
            &root,
            "20991231",
            "假:新聞B",
            "重剪",
            "PC1",
            "2099-12-31T07:01:00",
        )
        .unwrap();
        let day = load_day(&root, "20991231").unwrap();
        assert!(day["state"].is_null());
        assert_eq!(day["reviews"]["假新聞A"]["verdict"], "對");
        assert_eq!(day["reviews"]["假:新聞B"]["verdict"], "重剪");
        save_review(&root, "20991231", "假新聞A", "", "PC1", "x").unwrap();
        save_review(&root, "20991231", "沒確認過", "", "PC1", "x").unwrap();
        let day = load_day(&root, "20991231").unwrap();
        assert!(day["reviews"].get("假新聞A").is_none());
        assert!(save_review(&root, "20991231", "x", "亂寫", "PC1", "x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_root_is_an_error_not_an_empty_day() {
        let root = std::env::temp_dir().join("nst-cut-test-no-such-root");
        assert!(load_day(&root, "20991231").unwrap_err().contains("找不到"));
    }

    #[test]
    fn state_file_with_bom_is_read() {
        let root = temp_root("state");
        std::fs::create_dir_all(root.join("state")).unwrap();
        std::fs::write(
            root.join("state").join("20991231.json"),
            "\u{feff}{\"假\":{\"slug\":\"假\"}}",
        )
        .unwrap();
        let day = load_day(&root, "20991231").unwrap();
        assert_eq!(day["state"]["假"]["slug"], "假");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn range_header_parsing() {
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
        assert_eq!(parse_range("items=0-1", 100), None);
    }

    #[test]
    fn percent_decoding_handles_chinese_and_drive_paths() {
        assert_eq!(
            percent_decode("E%3A%5C%E5%89%AA%5Ca.mp4").as_deref(),
            Some(r"E:\剪\a.mp4")
        );
        assert_eq!(percent_decode("%ZZ"), None);
        assert_eq!(percent_decode("%E5"), None);
    }

    #[test]
    fn video_only_served_from_inside_root_and_only_mp4() {
        let root = temp_root("video");
        let outside = temp_root("video-outside");
        let previews = temp_root("video-previews");
        std::fs::write(previews.join("p.mp4"), b"pp").unwrap();
        std::fs::write(previews.join("0001.jpg"), b"jj").unwrap();
        std::fs::write(root.join("x.jpg"), b"x").unwrap();
        std::fs::write(root.join("a.mp4"), b"0123456789").unwrap();
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        std::fs::write(outside.join("b.mp4"), b"x").unwrap();
        let enc = |p: &Path| {
            p.display()
                .to_string()
                .replace('\\', "%5C")
                .replace(':', "%3A")
        };

        let r = serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&root.join("a.mp4"))),
            Some("bytes=2-5"),
        );
        assert_eq!(r.status(), 206);
        assert_eq!(r.body(), b"2345");
        assert_eq!(r.headers()["Content-Range"], "bytes 2-5/10");

        let r = serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&root.join("a.mp4"))),
            None,
        );
        assert_eq!(r.status(), 206);
        assert_eq!(r.body(), b"0123456789");

        assert_eq!(
            serve_video(
                &root,
                &previews,
                &format!("/{}", enc(&root.join("a.txt"))),
                None
            )
            .status(),
            403
        );
        assert_eq!(
            serve_video(
                &root,
                &previews,
                &format!("/{}", enc(&outside.join("b.mp4"))),
                None
            )
            .status(),
            404
        );
        let sneaky = root
            .join("..")
            .join(outside.file_name().unwrap())
            .join("b.mp4");
        assert_eq!(
            serve_video(&root, &previews, &format!("/{}", enc(&sneaky)), None).status(),
            404
        );
        assert_eq!(
            serve_video(
                &root,
                &previews,
                &format!("/{}", enc(&root.join("a.mp4"))),
                Some("bytes=50-")
            )
            .status(),
            416
        );
        // 預覽資料夾：片段和縮圖都能看；成品資料夾的 jpg 不放行
        let r = serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&previews.join("p.mp4"))),
            None,
        );
        assert_eq!(r.status(), 206);
        assert_eq!(r.body(), b"pp");
        let r = serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&previews.join("0001.jpg"))),
            None,
        );
        assert_eq!(r.headers()["Content-Type"], "image/jpeg");
        // 圖片整張回 200，不回 206（WebView2 的 <img> 收到 206 會顯示不出來）
        assert_eq!(r.status(), 200);
        assert_eq!(r.body(), b"jj");
        let r = serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&previews.join("0001.jpg"))),
            Some("bytes=0-0"),
        );
        assert_eq!(
            (r.status().as_u16(), r.body().len()),
            (200, 2),
            "圖片連 Range 都整張給"
        );
        assert_eq!(
            serve_video(
                &root,
                &previews,
                &format!("/{}", enc(&root.join("x.jpg"))),
                None
            )
            .status(),
            404
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&previews);
    }
    fn sender(stamp: &str, at: &str) -> Sender {
        Sender {
            by: "PC1".into(),
            at: at.into(),
            stamp: stamp.into(),
        }
    }

    #[test]
    fn request_is_written_whole_with_frames_and_comes_back_as_pending() {
        let root = temp_root("req");
        let name = write_request(
            &root,
            "20261208",
            "合成稿0600",
            26251.657933,
            2591,
            &sender("1", "2026-12-08 10:00:00"),
        )
        .unwrap();
        assert_eq!(name, "合成稿0600__1.json");
        let (pending, results) = load_requests(&root, "20261208");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["frames"], 2591);
        assert_eq!(pending[0]["file"], "合成稿0600__1.json");
        assert!(
            (pending[0]["end"].as_f64().unwrap() - (26251.657933 + 2591.0 * FRAME)).abs() < 0.001
        );
        assert!(results.is_empty());
        // 剪輯程式說錄影還沒錄完
        std::fs::write(
            root.join("requests/20261208/合成稿0600__1.wait.json"),
            r#"{"waiting":"錄影還沒錄完"}"#,
        )
        .unwrap();
        let (pending, _) = load_requests(&root, "20261208");
        assert_eq!(pending.len(), 1, "wait 檔不算另一筆需求");
        assert_eq!(pending[0]["waiting"], "錄影還沒錄完");
        // 太短、太長、空 slug 都擋
        assert!(write_request(&root, "20261208", "x", 1.0, 10, &sender("2", "")).is_err());
        assert!(write_request(&root, "20261208", "x", 1.0, 99_999, &sender("2", "")).is_err());
        assert!(write_request(&root, "20261208", " ", 1.0, 300, &sender("2", "")).is_err());
        assert!(write_request(&root, "20261208", "x", f64::NAN, 300, &sender("2", "")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn done_results_keep_only_the_latest_request_per_slug() {
        let root = temp_root("done");
        let done = root.join("requests/20261208/done");
        std::fs::create_dir_all(&done).unwrap();
        let put = |stem: &str, at: &str, ok: bool| {
            std::fs::write(
                done.join(format!("{stem}.json")),
                format!(r#"{{"slug":"甲0600","at":"{at}"}}"#),
            )
            .unwrap();
            std::fs::write(
                done.join(format!("{stem}.result.json")),
                format!(r#"{{"ok":{ok}}}"#),
            )
            .unwrap();
        };
        put("甲0600__b", "2026-12-08 10:05:00", true);
        put("甲0600__a", "2026-12-08 10:00:00", false);
        let (pending, results) = load_requests(&root, "20261208");
        assert!(pending.is_empty());
        assert_eq!(results["甲0600"]["result"]["ok"], true);
        assert_eq!(results["甲0600"]["request"]["at"], "2026-12-08 10:05:00");
        // load_day 一起帶出來（重開 App 接得回出片中／結果）
        let day = load_day(&root, "20261208").unwrap();
        assert_eq!(day["results"]["甲0600"]["result"]["ok"], true);
        assert_eq!(day["pending"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preview_names_dates_and_program_output() {
        assert!(valid_name("pv_12-a").is_ok());
        // 同一則同一段＝同一個名字（重用），範圍差 1 毫秒或張數不同就是別的；負的秒數（前一天）也合規則
        let n = media_name("pv", "20261209", 43210.4004, 43300.0, 0);
        assert_eq!(n, "pv20261209_43210400_43300000_0");
        assert_eq!(n, media_name("pv", "20261209", 43210.40041, 43300.0, 0));
        assert_ne!(n, media_name("pv", "20261209", 43210.401, 43300.0, 0));
        assert_ne!(media_name("th", "20261209", 1.0, 2.0, 24), media_name("th", "20261209", 1.0, 2.0, 12));
        assert!(valid_name(&media_name("th", "20261209", -12.5, 30.0, 24)).is_ok());
        for bad in ["", "..\\x", "a/b", "a.mp4", "中文"] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
        assert_eq!(iso_day("20261208"), "2026-12-08");
        let out = "索引…\n{\"ok\": true, \"out\": \"x.mp4\", \"frames\": 3}\n";
        assert_eq!(last_json_line(out).unwrap()["frames"], 3);
        assert!(last_json_line("Traceback\nboom").is_none());
    }

    #[test]
    fn old_previews_are_trimmed_newest_kept() {
        let dir = temp_root("trim");
        for i in 0..5 {
            std::fs::write(dir.join(format!("p{i}.mp4")), b"x").unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - i * 10);
            std::fs::File::options()
                .write(true)
                .open(dir.join(format!("p{i}.mp4")))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        trim_previews(&dir, 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into())
            .collect();
        left.sort();
        assert_eq!(left, ["p3.mp4", "p4.mp4"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn watch_is_running_only_with_a_fresh_beat_and_stopping_when_the_flag_is_down() {
        let root = temp_root("watch");
        let v = watch_view(&root, 1000.0);
        assert_eq!(
            (v["running"].as_bool(), v["lost"].as_bool()),
            (Some(false), Some(false)),
            "沒有狀態檔＝沒在跑"
        );
        let put = |state: &str, beat: f64| {
            std::fs::write(
                root.join("watch.json"),
                format!(r#"{{"state":"{state}","beat":{beat},"pid":7}}"#),
            )
            .unwrap();
        };
        put("running", 990.0);
        let v = watch_view(&root, 1000.0);
        assert_eq!(v["running"], true);
        assert_eq!(v["stopping"], false);
        assert_eq!(v["status"]["pid"], 7);
        std::fs::write(root.join("watch.stop"), "PC1").unwrap();
        assert_eq!(
            watch_view(&root, 1000.0)["stopping"],
            true,
            "按了停止、這一輪還沒做完"
        );
        put("running", 900.0);
        let v = watch_view(&root, 1000.0);
        assert_eq!(
            (
                v["running"].as_bool(),
                v["lost"].as_bool(),
                v["stopping"].as_bool()
            ),
            (Some(false), Some(true), Some(false)),
            "100 秒沒更新＝不在了"
        );
        put("stopped", 999.0);
        let v = watch_view(&root, 1000.0);
        assert_eq!(
            (v["running"].as_bool(), v["lost"].as_bool()),
            (Some(false), Some(false))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn valid_iso_day_and_evening_old_cutter_hint() {
        assert_eq!(valid_iso_day(" 2026-12-15 ").unwrap(), "2026-12-15");
        assert!(valid_iso_day("20261215").is_err());
        assert!(valid_iso_day("../2026-12-15").is_err());
        let hint = old_cutter_hint("error: invalid choice: 'evening'", r"C:\old");
        assert!(hint.contains("舊版") && hint.contains(r"C:\old"));
    }

    #[test]
    fn explorer_reveal_arg_keeps_select_flag_outside_quotes_for_spaces_and_commas() {
        assert_eq!(
            explorer_reveal_arg(r"E:\自動剪輯\1217\1600\最新》合成標題 有空白,逗號.mp4", true),
            r#"/select,"E:\自動剪輯\1217\1600\最新》合成標題 有空白,逗號.mp4""#
        );
        assert_eq!(
            explorer_reveal_arg(r"E:\自動剪輯\1217\1600", false),
            r#""E:\自動剪輯\1217\1600""#
        );
        // 即使路徑混入斜線也能統一轉成 explorer 認得的反斜線
        assert_eq!(
            explorer_reveal_arg("E:/自動剪輯/1217/1600/合成 檔.mp4", true),
            r#"/select,"E:\自動剪輯\1217\1600\合成 檔.mp4""#
        );
    }

    #[test]
    fn resolve_reveal_target_selects_file_or_falls_back_to_nearest_parent_inside_root() {
        let root = temp_root("reveal");
        let outside = temp_root("reveal-outside");
        let show_dir = root.join("1217").join("1600");
        std::fs::create_dir_all(&show_dir).unwrap();
        let clip = show_dir.join("合成 標題.mp4");
        std::fs::write(&clip, b"mp4").unwrap();
        let outside_file = outside.join("secret.txt");
        std::fs::write(&outside_file, b"x").unwrap();

        // 檔案存在：回傳檔案本身
        let p_file = resolve_reveal_target(&root, &clip.display().to_string()).unwrap();
        assert!(p_file.is_file());
        assert_eq!(p_file, std::fs::canonicalize(&clip).unwrap());

        // 檔案不存在但所屬節次資料夾存在：退回節次資料夾而非 root
        let missing = show_dir.join("已搬走.mp4");
        let p_parent = resolve_reveal_target(&root, &missing.display().to_string()).unwrap();
        assert!(p_parent.is_dir());
        assert_eq!(p_parent, std::fs::canonicalize(&show_dir).unwrap());

        // 空路徑：開 root
        let p_root = resolve_reveal_target(&root, "").unwrap();
        assert_eq!(p_root, std::fs::canonicalize(&root).unwrap());

        // root 外部既有檔案：拒絕
        assert!(resolve_reveal_target(&root, &outside_file.display().to_string()).is_err());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn load_day_and_watch_view_expose_delivery_progress_alerts_and_wake_flag() {
        let root = temp_root("deliver-state");
        std::fs::create_dir_all(root.join("delivered")).unwrap();
        std::fs::write(
            root.join("config.json"),
            r#"{"deliver_root":"\\\\nas\\upload"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("delivered").join("20261217.json"),
            r#"{"合成稿1800":{"status":"error","error_kind":"disk_full","error":"空間不足"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("delivered").join("active.json"),
            r#"{"day":"20261217","slug":"合成進行1800","percent":45}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("delivered").join("alert.json"),
            r#"{"20261217|合成稿1800":{"slug":"合成稿1800","error_kind":"disk_full","error":"空間不足"}}"#,
        )
        .unwrap();

        let day = load_day(&root, "20261217").unwrap();
        assert_eq!(day["deliver_enabled"], true);
        assert_eq!(day["delivered"]["合成稿1800"]["error_kind"], "disk_full");
        assert_eq!(day["delivering"]["percent"], 45);

        let w = watch_view(&root, 1000.0);
        assert_eq!(w["deliver_alerts"]["20261217|合成稿1800"]["error_kind"], "disk_full");
        assert_eq!(w["delivering"]["slug"], "合成進行1800");

        // 存審查結果應自動觸發 .wake 喚醒旗標
        save_review(&root, "20261217", "合成喚醒1800", "對", "PC1", "2026-12-17T18:40:00").unwrap();
        assert!(root.join("delivered").join(".wake").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }
}
