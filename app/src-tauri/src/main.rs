#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cut;
mod cutter;
mod inews;
mod weather;

use news_script_core::config::Config;
use news_script_core::gemini::{self, GeminiConfig};
use news_script_core::model::{NewsEntry, Outcome};
use news_script_core::{import_files, parse};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

const KEYRING_SERVICE: &str = "news-script-tool";
const KEYRING_USER: &str = "gemini_api_key";
const KEYRING_INEWS_USER: &str = "inews_username";
const KEYRING_INEWS_PASS: &str = "inews_password";
const COLLAB_WINDOW_LABEL: &str = "collab";

/// 每個協作操作的流水號，用來確認回覆屬於哪一次請求。
static NEXT_COLLAB_REQUEST_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
const COLLAB_URL: &str = "https://small-helper-4-20260724.ebclan1.chatgpt.site/helper4";
const DEFAULT_COLLAB_ROOM: &str = "helper4-blank-room-20260724";

/// 正規化小幫手房間名稱（跟小幫手前端 normalizeRoom 規則一致：空白轉 `-`，僅保留英數字／底線／`-`／中文）。
fn normalize_collab_room(raw: &str) -> String {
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

/// 依設定的房間名稱組出小幫手網址；一律帶 `?room=` 明確指定房間，避免視窗殘留的
/// `localStorage.collabWordRoom` 在切回預設房間時把頁面拉回舊房。
fn build_collab_url(room: &str) -> Result<tauri::Url, String> {
    let mut url = tauri::Url::parse(COLLAB_URL).map_err(|e| e.to_string())?;
    let norm = normalize_collab_room(room);
    let effective = if norm.is_empty() { DEFAULT_COLLAB_ROOM } else { norm.as_str() };
    url.query_pairs_mut().append_pair("room", effective);
    Ok(url)
}

fn collab_url_room(url: &tauri::Url) -> String {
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

/// 拿鎖，而且不怕「毒化」。
///
/// Rust 的 Mutex 會在「有人持鎖時 panic」之後把鎖標記成毒化，之後每次 `lock()` 都回
/// 傳 Err。原本每一處都寫 `.unwrap()`，等於毒化後每一個功能都會再 panic 一次 ——
/// 一次意外變成整個 App 永久故障，而且 `windows_subsystem = "windows"` 下沒有任何
/// 訊息，就是無聲當掉（v0.1.9 那次閃退的同一種死法）。
///
/// 這裡存的是設定、回覆通道、iNEWS 連線狀態這類「整個換掉」的值，不是改到一半就會
/// 壞掉的結構，所以毒化之後把裡面的值直接拿出來用是安全的。
pub fn lock_or_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct AppState {
    config: Mutex<Config>,
    /// Holds the reply channel for an in-flight scrape while we wait for the
    /// injected script running in the collab webview to call `receive_scraped_text`,
    /// together with the id of the request that is waiting for it.
    ///
    /// 編號是為了擋「回覆送錯對象」：兩個協作操作重疊時，第二個等待者會收到第一個
    /// 腳本的回覆（例如比對收到「已寫入 12 行」當成文件內容，於是整份文件在比對眼中
    /// 只有一行，每一則都被判成不在文件裡 —— 然後整批重複寫進協作文件）。
    scrape_reply: Mutex<Option<(u64, tokio::sync::oneshot::Sender<Result<String, String>>)>>,
    /// 協作操作一次只跑一個。讀文件、寫入、校正時間都走同一條 eval→回覆的通道，
    /// 沒有這把鎖就會互搶。
    collab_turn: tokio::sync::Mutex<()>,
    /// iNEWS 的控制連線與稿件快取，跨輪保留。Arc 是因為 FTP 是阻塞的，要帶進
    /// `spawn_blocking`；Mutex 同時保證兩輪不會同時跑。
    inews: std::sync::Arc<Mutex<inews::InewsState>>,
    /// 比對寫進決策紀錄的上一份內容：一樣就不重複寫（自動刷新每分鐘都會比對）。
    last_compare_log: Mutex<String>,
    /// 時間校正跨輪要記得的東西（連續幾輪同一個新時間、已經記過的略過原因）。
    time_fix: Mutex<TimeFixState>,
    /// 協作文件大量變動偵測（v0.3.29）。
    bulk: Mutex<BulkWatch>,
    /// 今天看過的節次範圍（播出日, 節次 → 範圍）：比對時判斷沒帶時間的抓新行是不是同一次
    /// 播出（v0.3.31）。每輪讀 rundown 後更新，換播出日清掉。
    show_ranges: Mutex<(String, std::collections::HashMap<String, news_script_core::doc_match::ShowRange>)>,
    /// 協作視窗網頁載入到哪（v0.4.2，白畫面提醒用）。
    collab_page: Mutex<CollabPage>,
}

/// 協作文件大量變動（v0.3.29）：每次讀文件記下今天段落有幾行，跟上一次比，扣掉工具自己
/// 寫進去的行數，還差 `bulk_change_lines` 行以上（有人整段貼上或刪掉，不管是在 App 的
/// 協作視窗還是別人的瀏覽器）就暫停寫入和時間校正 `bulk_change_wait_seconds` 秒，等文件
/// 穩定再動。11/15 16:42 有人貼上約 100 行、之後又兩次刪掉約 47 行，那段時間的時間校正
/// 跟人工編輯撞在一起，有幾則時間不見。
#[derive(Default)]
struct BulkWatch {
    day: String,
    lines: Option<usize>,
    /// 上次讀文件之後，工具自己寫進去的行數。
    own: usize,
    hold_until: Option<std::time::Instant>,
}

/// 讀到文件後呼叫：更新紀錄，正在等待的話回傳還要等幾秒。
fn bulk_check(state: &AppState, doc_text: &str, today: &str, cfg: &news_script_core::config::Config) -> Option<u64> {
    let wait = cfg.inews.bulk_change_wait_seconds;
    if wait == 0 {
        return None;
    }
    let n = news_script_core::doc_match::date_section(doc_text, today)
        .map_or_else(|| doc_text.lines().count(), |s| s.lines().count());
    let mut w = lock_or_recover(&state.bulk);
    let (left, log) = bulk_step(&mut w, today, n, cfg.inews.bulk_change_lines, wait, std::time::Instant::now());
    if let (Some(line), Some(dir)) = (log, inews_log_dir()) {
        inews::append_log(&dir, &line);
    }
    left
}

/// `bulk_check` 的判斷本身（不碰 App 狀態、不寫紀錄，方便測）：回傳（還要等幾秒，要寫的紀錄）。
fn bulk_step(
    w: &mut BulkWatch,
    today: &str,
    n: usize,
    threshold: u32,
    wait: u64,
    now: std::time::Instant,
) -> (Option<u64>, Option<String>) {
    if w.day != today {
        *w = BulkWatch { day: today.to_string(), lines: Some(n), ..Default::default() };
        return (None, None);
    }
    let mut log = None;
    if let Some(prev) = w.lines {
        let delta = n as i64 - prev as i64 - w.own as i64;
        if delta.unsigned_abs() >= u64::from(threshold.max(1)) {
            w.hold_until = Some(now + std::time::Duration::from_secs(wait));
            log = Some(format!(
                "[大量變動] 今天段落 {prev} → {n} 行（扣掉工具寫的 {} 行，變動 {delta:+} 行），暫停寫入與時間校正 {wait} 秒",
                w.own
            ));
        }
    }
    w.lines = Some(n);
    w.own = 0;
    (w.hold_until.and_then(|t| t.checked_duration_since(now)).map(|d| d.as_secs().max(1)), log)
}

#[cfg(test)]
mod bulk_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_big_paste_or_delete_holds_for_a_minute_but_the_tools_own_writes_do_not() {
        let t0 = Instant::now();
        let mut w = BulkWatch::default();
        assert_eq!(bulk_step(&mut w, "1115", 629, 20, 60, t0).0, None, "第一次只記下來");
        // 工具自己寫了 7 行：不算。
        w.own = 7;
        assert_eq!(bulk_step(&mut w, "1115", 636, 20, 60, t0).0, None);
        // 有人一次貼上 90 行（11/15 16:42 的樣子）：暫停 60 秒。
        let (left, log) = bulk_step(&mut w, "1115", 726, 20, 60, t0);
        assert_eq!(left, Some(60));
        assert!(log.unwrap().contains("+90"));
        // 30 秒後還在等；這段時間文件沒再大動，60 秒到了就恢復。
        assert_eq!(bulk_step(&mut w, "1115", 726, 20, 60, t0 + Duration::from_secs(30)).0, Some(30));
        assert_eq!(bulk_step(&mut w, "1115", 727, 20, 60, t0 + Duration::from_secs(61)).0, None);
        // 刪掉 47 行也算；等待中又大動就重新計時。
        assert_eq!(bulk_step(&mut w, "1115", 680, 20, 60, t0 + Duration::from_secs(70)).0, Some(60));
        // 同事一般打一則稿（幾行）不算。
        let mut w = BulkWatch::default();
        bulk_step(&mut w, "1115", 700, 20, 60, t0);
        assert_eq!(bulk_step(&mut w, "1115", 706, 20, 60, t0).0, None);
        // 換日重新開始，不跟前一天比。
        assert_eq!(bulk_step(&mut w, "1116", 5, 20, 60, t0).0, None);
    }
}

#[derive(Default)]
struct TimeFixState {
    seen: news_script_core::doc_match::TimeStreaks,
    /// 今天已經寫進決策紀錄的 `[校正略過]`，同一個原因只記一次。
    logged: std::collections::HashSet<String>,
    day: String,
}

fn config_path() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .map(|d| d.config_dir().join("config.toml"))
}

fn load_config_from_disk_or_default() -> Config {
    let mut loaded_ok = true;
    let mut cfg = match config_path() {
        Some(path) if path.exists() => match news_script_core::config::load_from_path(&path) {
            Ok(c) => c,
            Err(e) => {
                // 絕不靜默覆寫損毀或手改寫錯的 config.toml：先留 .bad.<timestamp> 備份再退回預設值。
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_file_name(format!("config.toml.bad.{stamp}"));
                match std::fs::copy(&path, &backup) {
                    Ok(_) => eprintln!(
                        "[設定] 讀取 {} 失敗（{e}），已備份原檔至 {} 並暫用預設值",
                        path.display(),
                        backup.display()
                    ),
                    Err(be) => {
                        loaded_ok = false;
                        eprintln!(
                            "[設定] 讀取 {} 失敗（{e}），且備份原檔失敗（{be}），本次不覆寫磁碟設定",
                            path.display()
                        );
                    }
                }
                Config::default()
            }
        },
        _ => Config::default(),
    };

    // A saved list shadows its default entirely, so without this any newly shipped
    // default (a new style, a new refresh keyword) would never reach a machine that
    // already has a config file -- which is every machine that has opened settings.
    // Persist immediately so the merge happens once rather than on every launch.
    if news_script_core::config::migrate(&mut cfg) && loaded_ok {
        if let Some(path) = config_path() {
            if let Err(e) = news_script_core::config::save_to_path(&cfg, &path) {
                eprintln!("[設定] 寫回升級後設定檔失敗：{e}");
            }
        }
    }
    cfg
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind")]
enum EntryDto {
    Passed(EntryFields),
    UnknownStyle(EntryFields),
    NeedsManualContent(EntryFields),
    FilteredByStyle(EntryFields),
    /// Carries the full entry like every other bucket (reason first in `warnings`),
    /// so it can be ticked for output.
    ParseFailed(EntryFields),
}

#[derive(Serialize, Clone)]
struct EntryFields {
    file_name: String,
    slug: String,
    style: String,
    time: String,
    group: String,
    title: String,
    /// Label for the slug line; composed at output time so `slug` itself stays
    /// exactly as iNews wrote it and keeps matching against the shared doc.
    slug_marker: String,
    /// 電連類的 `(TEL)`，輸出時放在 slug 行最前面（見 logic.js `slugLineMarker`）。
    tel_marker: String,
    body: String,
    raw_title: String,
    raw_body: String,
    warnings: Vec<String>,
}

impl From<&NewsEntry> for EntryFields {
    fn from(e: &NewsEntry) -> Self {
        EntryFields {
            file_name: e.file_name.clone(),
            slug: e.slug.clone(),
            style: e.style.clone(),
            time: e.time.clone(),
            group: e.group.clone(),
            title: e.title.clone(),
            slug_marker: e.slug_marker.clone(),
            tel_marker: e.tel_marker.clone(),
            body: e.body.clone(),
            raw_title: e.raw_title.clone(),
            raw_body: e.raw_body.clone(),
            warnings: e.warnings.clone(),
        }
    }
}

#[derive(Serialize)]
struct ImportSummaryDto {
    total_files: usize,
    loaded: usize,
    passed: usize,
    filtered: usize,
    unknown: usize,
    needs_manual: usize,
    failed: usize,
    entries: Vec<EntryDto>,
    /// Only set by `import_inews`: which show was read and which story each entry is.
    #[serde(skip_serializing_if = "Option::is_none")]
    inews: Option<inews::InewsMeta>,
}

/// Tauri v2 does not ACL-gate app-defined commands (only plugin commands go through
/// the capabilities system) -- and `withGlobalTauri` exposes `window.__TAURI__` to
/// every webview the app creates, including the `collab` window that loads a
/// third-party remote origin we don't control. Without this guard, that remote
/// page's own script could call any of these commands directly (read/write files,
/// read/change the Gemini API key, etc.), not just the scraper snippet we `eval`
/// into it. Every command below except `receive_scraped_text` must reject callers
/// that aren't the app's own main window.
fn require_main_window(window: &tauri::Window) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("此操作僅限主視窗呼叫".to_string())
    }
}

fn read_txt_files(folder: &str) -> std::io::Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        // Case-insensitive: an export saved as `.TXT` used to be skipped without a word.
        if path.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("txt")) {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let bytes = std::fs::read(&path)?;
            let text = parse::decode_and_normalize(&bytes);
            files.push((name, text));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// The shared half of every import: a list of (file name, txt text) goes through
/// `import_files` exactly as a folder of manual exports would, so iNEWS and folder
/// imports can never drift apart in how they judge a script.
async fn import_texts(files: &[(String, String)], cfg: &Config) -> ImportSummaryDto {
    let total_files = files.len();
    let mut summary = import_files(files, cfg);
    weather::fill_manual_weather(&mut summary.needs_manual).await;
    // 氣象稿沒內文也寫入（v0.3.11）：補完 0822 的內文之後，還是空的才移到通過。
    news_script_core::pass_weather_without_body(&mut summary);

    let mut entries = Vec::new();
    for e in &summary.passed {
        entries.push(EntryDto::Passed(e.into()));
    }
    for o in &summary.unknown {
        if let Outcome::UnknownStyle(e) = o {
            entries.push(EntryDto::UnknownStyle(e.into()));
        }
    }
    for o in &summary.needs_manual {
        if let Outcome::NeedsManualContent(e) = o {
            entries.push(EntryDto::NeedsManualContent(e.into()));
        }
    }
    for o in &summary.filtered {
        if let Outcome::FilteredByStyle(e) = o {
            entries.push(EntryDto::FilteredByStyle(e.into()));
        }
    }
    for o in &summary.failed {
        if let Outcome::ParseFailed { entry, .. } = o {
            entries.push(EntryDto::ParseFailed(entry.as_ref().into()));
        }
    }

    ImportSummaryDto {
        total_files,
        loaded: summary.loaded,
        passed: summary.passed.len(),
        filtered: summary.filtered.len(),
        unknown: summary.unknown.len(),
        needs_manual: summary.needs_manual.len(),
        failed: summary.failed.len(),
        entries,
        inews: None,
    }
}

#[tauri::command]
async fn import_folder(window: tauri::Window, state: tauri::State<'_, AppState>, folder: String) -> Result<ImportSummaryDto, String> {
    require_main_window(&window)?;
    let files = read_txt_files(&folder).map_err(|e| e.to_string())?;
    let cfg = lock_or_recover(&state.config).clone();
    Ok(import_texts(&files, &cfg).await)
}

// --- iNEWS FTP ---

fn inews_credentials() -> Result<inews::Credentials, String> {
    let get = |user: &str| {
        keyring::Entry::new(KEYRING_SERVICE, user)
            .ok()
            .and_then(|e| e.get_password().ok())
            .filter(|v| !v.is_empty())
    };
    match (get(KEYRING_INEWS_USER), get(KEYRING_INEWS_PASS)) {
        (Some(user), Some(pass)) => Ok(inews::Credentials { user, pass }),
        _ => Err("尚未設定 iNEWS 帳號密碼，請到設定頁輸入。".to_string()),
    }
}

/// 自動刷新的節次狀態存檔（重開 App 後接續換節收尾）：`%APPDATA%\\ebc\\news-script-tool\\state\\inews-session.json`。
fn inews_state_file() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .and_then(|d| d.config_dir().parent().map(|p| p.join("state").join("inews-session.json")))
}

/// 前端的寫入進度存檔（v0.3.38）：上一則寫到哪一節、哪些節次已收尾、收尾後要接的節目
/// 分隔線。原本只在記憶體，11/19 22:03 重開後 `==== 22 關鍵時刻 ====` 沒寫。內容由前端
/// 決定（JSON 字串），這裡只負責存取。跟 inews-session.json 放同一個資料夾。
fn write_session_file() -> Option<std::path::PathBuf> {
    inews_state_file().map(|p| p.with_file_name("write-session.json"))
}

#[tauri::command]
fn load_write_session(window: tauri::Window) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    match write_session_file() {
        Some(p) if p.exists() => std::fs::read_to_string(p).map(Some).map_err(|e| e.to_string()),
        _ => Ok(None),
    }
}

#[tauri::command]
fn save_write_session(window: tauri::Window, json: String) -> Result<(), String> {
    require_main_window(&window)?;
    let path = write_session_file().ok_or_else(|| "找不到狀態存放路徑".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

// --- 視窗大小（v0.3.51） ------------------------------------------------------------------
// 預設：螢幕（實際像素）小一級的常見尺寸；設定頁可以直接選；手動拉也行。關 App 時記住大小，
// 下次照這個大小開（記住的比現在的螢幕大，就改用自動）。

const WINDOW_PRESETS: [(u32, u32); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];

/// 寬高都比螢幕小的最大一級。1080 的螢幕 → 1280×720；4K → 2560×1440。
/// 720 的螢幕沒有更小的一級，回 None＝最大化。
fn auto_window_size(screen: (u32, u32)) -> Option<(u32, u32)> {
    WINDOW_PRESETS.iter().rev().copied().find(|&(w, h)| w < screen.0 && h < screen.1)
}

/// 開 App 時用哪個大小：記住的放得進螢幕就用它，否則用自動。
fn initial_window_size(remembered: Option<(u32, u32)>, screen: (u32, u32)) -> Option<(u32, u32)> {
    match remembered {
        Some((w, h)) if w <= screen.0 && h <= screen.1 => Some((w, h)),
        _ => auto_window_size(screen),
    }
}

/// 設定頁的選項：`auto` 或 `1920x1080`。
fn parse_window_preset(preset: &str, screen: (u32, u32)) -> Result<Option<(u32, u32)>, String> {
    if preset == "auto" {
        return Ok(auto_window_size(screen));
    }
    let (w, h) = preset.split_once('x').ok_or_else(|| format!("看不懂的視窗大小：{preset}"))?;
    let size = (w.parse::<u32>().map_err(|e| e.to_string())?, h.parse::<u32>().map_err(|e| e.to_string())?);
    if !WINDOW_PRESETS.contains(&size) {
        return Err(format!("不支援的視窗大小：{preset}"));
    }
    Ok(Some(size))
}

fn window_size_file() -> Option<std::path::PathBuf> {
    inews_state_file().map(|p| p.with_file_name("window.json"))
}

fn load_window_size() -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(window_size_file()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let size = (u32::try_from(v["width"].as_u64()?).ok()?, u32::try_from(v["height"].as_u64()?).ok()?);
    (size.0 >= 640 && size.1 >= 400).then_some(size)
}

fn save_window_size(size: (u32, u32)) -> Result<(), String> {
    let path = window_size_file().ok_or_else(|| "找不到狀態存放路徑".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "width": size.0, "height": size.1 }).to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// 視窗相關的錯誤不影響使用，記進決策紀錄就好。
fn log_window_error(what: &str, e: impl std::fmt::Display) {
    if let Some(dir) = inews_log_dir() {
        inews::append_log(&dir, &format!("[視窗] {what}失敗：{e}"));
    }
}

/// 拉視窗時最後的大小（最大化、最小化不算），關 App 時寫檔。
static WINDOW_PENDING: Mutex<Option<(u32, u32)>> = Mutex::new(None);

macro_rules! screen_of {
    ($w:expr) => {{
        let monitor = match $w.current_monitor() {
            Ok(Some(m)) => Some(m),
            _ => $w.primary_monitor().ok().flatten(),
        };
        monitor.map(|m| (m.size().width, m.size().height))
    }};
}

macro_rules! apply_window_size {
    ($w:expr, $size:expr) => {{
        match $size {
            Some((w, h)) => {
                if let Err(e) = $w.unmaximize() {
                    log_window_error("取消最大化", e);
                }
                if let Err(e) = $w.set_size(tauri::PhysicalSize::new(w, h)) {
                    log_window_error("調整大小", e);
                }
                if let Err(e) = $w.center() {
                    log_window_error("置中", e);
                }
            }
            None => {
                if let Err(e) = $w.maximize() {
                    log_window_error("最大化", e);
                }
            }
        }
    }};
}

#[tauri::command]
fn set_window_size(window: tauri::Window, preset: String) -> Result<String, String> {
    require_main_window(&window)?;
    let screen = screen_of!(window).ok_or_else(|| "讀不到螢幕大小".to_string())?;
    let size = parse_window_preset(preset.trim(), screen)?;
    apply_window_size!(window, size);
    match size {
        Some(s) => {
            *lock_or_recover(&WINDOW_PENDING) = Some(s);
            save_window_size(s)?;
            Ok(format!("視窗改成 {}×{}（螢幕 {}×{}），下次開 App 也是這個大小。", s.0, s.1, screen.0, screen.1))
        }
        None => Ok(format!("螢幕 {}×{} 沒有更小一級的尺寸，視窗改成最大化。", screen.0, screen.1)),
    }
}

/// 決策紀錄資料夾：`%APPDATA%\\ebc\\news-script-tool\\logs`（設定檔在同一層的 `config`）。
fn inews_log_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .and_then(|d| d.config_dir().parent().map(|p| p.join("logs")))
}

/// 剪輯工具用的每節資料夾：`%APPDATA%\ebc\news-script-tool\rundown`，跟 `logs` 同一層。
/// 搜尋用的本地紀錄：`%APPDATA%\ebc\news-script-tool\search`，跟 `rundown` 同一層（v0.3.15）。
fn inews_search_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .and_then(|d| d.config_dir().parent().map(|p| p.join("search")))
}

fn inews_rundown_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .and_then(|d| d.config_dir().parent().map(|p| p.join("rundown")))
}

/// 從 iNEWS FTP 讀當節次的 rundown，把已播出、有效範圍內的稿件轉成跟手動「匯出
/// 延伸文稿」相同的 txt，再走跟 `import_folder` 完全相同的流程。`auto` = 自動刷新
/// 的一輪（會做換節最後同步與延遲補掃）；`session_start` = 剛打開自動刷新。
/// 每一輪（含失敗）都附加一行到決策紀錄。
#[tauri::command]
async fn import_inews(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    auto: Option<bool>,
    session_start: Option<bool>,
) -> Result<ImportSummaryDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let creds = inews_credentials()?;
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let mode = if auto.unwrap_or(false) {
        inews::FetchMode::Auto { session_start: session_start.unwrap_or(false) }
    } else {
        inews::FetchMode::Manual
    };
    let log_dir = inews_log_dir();
    let state_file = inews_state_file();
    let rundown_dir = inews_rundown_dir();
    let search_dir = inews_search_dir();
    let (day, _) = inews::broadcast_days(inews::taipei_now(), &inews_cfg.broadcast_day_start);
    let ranges_day = day.clone();
    let fetched = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        if let inews::FetchMode::Auto { session_start } = mode {
            // 只接續同一個播出日的狀態：隔天的同名節次是另一節。
            let saved = state_file
                .as_ref()
                .filter(|_| session_start)
                .and_then(|f| std::fs::read_to_string(f).ok())
                .and_then(|t| serde_json::from_str::<inews::SavedSession>(&t).ok())
                .filter(|s| s.day == day);
            st.set_resume(saved);
        }
        let mut r = st.fetch(&inews_cfg, &creds, inews::taipei_seconds_of_day(), mode);
        if let (Ok(_), inews::FetchMode::Auto { .. }, Some(f)) = (&r, mode, &state_file) {
            if let Ok(json) = serde_json::to_string(&st.saved(&day)) {
                let _ = f.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(f, json);
            }
        }
        if let Some(dir) = &log_dir {
            let tag = if mode == inews::FetchMode::Manual { "[手動]" } else { "[自動]" };
            match &r {
                Ok(f) => {
                    inews::append_log(dir, &format!("{tag} {}", f.log_line));
                    for line in &f.extra_logs {
                        inews::append_log(dir, line);
                    }
                    // 異常那一輪的前後兩輪 rundown（v0.3.11）：寫不進去只少一份診斷資料。
                    if let Some(json) = &f.anomaly_dump {
                        let stamp = inews::taipei_now().format("%Y%m%d-%H%M%S");
                        let _ = std::fs::write(dir.join(format!("anomaly-{stamp}.json")), json);
                    }
                }
                Err(e) => inews::append_log(dir, &format!("{tag} 錯誤：{e}")),
            }
        }
        // 剪輯工具用的 rundown JSON：寫不進去只留警告，不影響匯入。
        if let Ok(f) = &mut r {
            let snapshots = std::mem::take(&mut f.rundown);
            let written = rundown_dir.as_ref().map(|dir| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    inews::write_rundown(dir, inews::taipei_now(), &inews_cfg.broadcast_day_start, snapshots)
                }))
                .unwrap_or_else(|_| Err("寫入時發生未預期錯誤".to_string()))
            });
            if let (Some(Err(e)), Some(dir)) = (written, &log_dir) {
                inews::append_log(dir, &format!("[rundown] 警告：寫入 rundown JSON 失敗：{e}"));
            }
            // 搜尋用的本地紀錄（v0.3.15）：同樣寫不進去只留警告。
            let search = std::mem::take(&mut f.search);
            let written = search_dir.as_ref().map(|dir| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    inews::write_search(dir, inews::taipei_now(), &inews_cfg.broadcast_day_start, search)
                }))
                .unwrap_or_else(|_| Err("寫入時發生未預期錯誤".to_string()))
            });
            if let (Some(Err(e)), Some(dir)) = (written, &log_dir) {
                inews::append_log(dir, &format!("[搜尋紀錄] 警告：寫入失敗：{e}"));
            }
        }
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    {
        let mut ranges = lock_or_recover(&state.show_ranges);
        if ranges.0 != ranges_day {
            *ranges = (ranges_day, Default::default());
        }
        for r in fetched.ranges {
            ranges.1.insert(r.show.clone(), r);
        }
    }
    let mut dto = import_texts(&fetched.files, &cfg).await;
    dto.inews = Some(fetched.meta);
    Ok(dto)
}

#[derive(Serialize)]
struct SlugSearchDto {
    /// 播出日 `2026-11-11`。
    date: String,
    /// 當天的檔案裡有幾節、幾則稿（讓使用者知道資料涵蓋多少）。
    shows: usize,
    stories: usize,
    hits: Vec<news_script_core::search::SlugHit>,
}

/// 當天 rundown 的 slug 搜尋（v0.3.15）：讀 App 每一輪存的搜尋紀錄 `search\YYYYMMDD\index.json`
/// （跟剪輯工具的 rundown 檔分開，帶播出時間），只讀不寫，不打 iNEWS。只有 App 開著時讀過的
/// 節次會在裡面。
#[tauri::command]
fn search_rundown_slugs(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    query: String,
) -> Result<SlugSearchDto, String> {
    require_main_window(&window)?;
    let day_start = lock_or_recover(&state.config).inews.broadcast_day_start.clone();
    let dir = inews_search_dir().ok_or_else(|| "找不到搜尋紀錄資料夾路徑".to_string())?;
    let date = inews::broadcast_date(inews::taipei_now(), &day_start);
    let path = dir.join(date.format("%Y%m%d").to_string()).join("index.json");
    let mut day = match std::fs::read_to_string(&path) {
        Ok(text) => news_script_core::search::SearchDay::from_json(&text).map_err(|e| format!("讀不懂 {}：{e}", path.display()))?,
        Err(_) => news_script_core::search::SearchDay::default(),
    };
    // 同一天更早的節次只在剪輯工具的 rundown 檔（搜尋紀錄是 0.3.16 之後才開始存的）：
    // 補進來一起搜，今天全部都找得到（v0.3.16）。只讀，讀不到就算了。
    if let Some(rundown) = inews_rundown_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join(format!("{}.json", date.format("%Y%m%d")))).ok())
        .and_then(|text| news_script_core::rundown::RundownDay::from_json(&text).ok())
    {
        day.fill_from_rundown(&rundown);
    }
    let hits = news_script_core::search::search_slugs(&day, &query, |show| inews::show_day_order(&day_start, show));
    Ok(SlugSearchDto {
        date: date.format("%Y-%m-%d").to_string(),
        shows: day.shows.len(),
        stories: day.shows.values().map(Vec::len).sum(),
        hits,
    })
}


#[derive(Serialize)]
struct EveningRecordsDto {
    summary: ImportSummaryDto,
    /// 時段內挑到幾則（含之後被當成非新聞濾掉的列）。
    picked: usize,
    /// 時段內有、但本地沒有原文的 slug（舊紀錄或從 rundown 檔補的）。
    missing: Vec<String>,
    from: String,
    to: String,
    /// 這次稿從哪來（v0.3.50）：「本地紀錄」或「iNEWS 1800 節」。
    source: String,
    /// 改走 iNEWS 的原因（本地紀錄為什麼不能用）；走本地紀錄時是空的。
    fallback_reason: String,
}

/// 本地紀錄這條路：有稿回 Ok(Some)，沒有紀錄或時段內沒稿回 Ok(None) 加原因，讀不懂紀錄回 Err。
type EveningPick = (Vec<(String, String)>, usize, Vec<String>);

fn evening_from_records(cfg: &Config, day: chrono::NaiveDate, from: &str, to: &str) -> Result<Result<EveningPick, String>, String> {
    let date = day.format("%Y-%m-%d");
    let dir = inews_search_dir().ok_or_else(|| "找不到搜尋紀錄資料夾路徑".to_string())?;
    let path = dir.join(day.format("%Y%m%d").to_string()).join("index.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Err(format!("這台電腦沒有 {date} 的本地紀錄（那天 App 沒開著，或已超過保留天數）")));
    };
    let search_day = news_script_core::search::SearchDay::from_json(&text).map_err(|e| format!("讀不懂 {}：{e}", path.display()))?;
    let picked = news_script_core::search::stories_in_window(&search_day, from, to);
    if picked.is_empty() {
        return Ok(Err(format!("這台電腦 {date} 的本地紀錄裡沒有 {from}～{to} 播出的稿（那段時間 App 可能沒開著）")));
    }
    let mut files = Vec::new();
    let mut missing = Vec::new();
    let mut names = Vec::new();
    for (_, s) in &picked {
        match inews::read_search_story(&dir, day, &s.id, &s.version) {
            Some(raw) => {
                let story = news_script_core::inews::parse_nsml(&raw);
                let fill = (cfg.inews.fill_computed_time && !s.air_time.is_empty()).then_some(s.air_time.as_str());
                files.push(news_script_core::inews::story_to_text(&story, fill));
                names.push(story.title().to_string());
            }
            None => missing.push(s.slug.clone()),
        }
    }
    let file_names = news_script_core::inews::unique_file_names(&names);
    Ok(Ok((file_names.into_iter().zip(files).collect(), picked.len(), missing)))
}

/// 晚報「抓晚報稿」（v0.3.30 從紀錄抓；v0.3.50 加第二條路）。一個按鈕，背後依序試：
/// 1. 這台電腦的本地搜尋紀錄（App 那天開著就有，含原文）。
/// 2. 沒有的話，直接讀 iNEWS 的晚報節次（設定 `evening.inews_show`，預設 1800），用跟自動刷新
///    同一套方法算播出時間，挑時段內、已經播出的稿。只限今天的播出日：iNEWS 上的節次 rundown
///    每天沿用，過了那天讀到的就是別天的稿。
/// 兩條都不行才請使用者用「匯入資料夾」。結果走跟「匯入資料夾」一模一樣的匯入流程，前端接著
/// 照原本的規則比對協作文件。
#[tauri::command]
async fn load_evening_from_records(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    date: String,
) -> Result<EveningRecordsDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let day = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").map_err(|_| format!("日期格式不對：{date}"))?;
    let (from, to) = (cfg.evening.window_start.trim().to_string(), cfg.evening.window_end.trim().to_string());
    let log = |line: String| {
        if let Some(log_dir) = inews_log_dir() {
            inews::append_log(&log_dir, &line);
        }
    };

    // 1. 本地紀錄
    let reason = match evening_from_records(&cfg, day, &from, &to)? {
        Ok((files, picked, missing)) => {
            let summary = import_texts(&files, &cfg).await;
            log(format!("[晚報] 從紀錄抓 {date} {from}～{to}：{picked} 則，缺原文 {} 則", missing.len()));
            return Ok(EveningRecordsDto {
                summary,
                picked,
                missing,
                from,
                to,
                source: "本地紀錄".into(),
                fallback_reason: String::new(),
            });
        }
        Err(reason) => reason,
    };

    // 2. 直接讀 iNEWS（只限今天的播出日）
    let fail = |why: String| {
        let msg = format!("{reason}；{why}。請改用「更多 → 匯入資料夾」匯入從 iNEWS 匯出的晚報稿。");
        log(format!("[晚報] {date} 抓不到：{msg}"));
        msg
    };
    let now = inews::taipei_now();
    let today = inews::broadcast_date(now, &cfg.inews.broadcast_day_start);
    if day != today {
        return Err(fail(format!("iNEWS 上只有今天（{}）的 rundown，讀不到 {date} 的稿", today.format("%Y-%m-%d"))));
    }
    let creds = inews_credentials().map_err(|e| fail(format!("也沒辦法連 iNEWS（{e}）")))?;
    let show = cfg.evening.inews_show.trim().to_string();
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let show2 = show.clone();
    let rows = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        st.read_show_with_air_times(&inews_cfg, &creds, &show2)
    })
    .await
    .map_err(|e| fail(format!("讀 iNEWS {show} 節時出錯（{e}）")))?
    .map_err(|e| fail(format!("讀 iNEWS {show} 節失敗（{e}）")))?;
    let bds = parse_broadcast_day_start_secs(&cfg.inews.broadcast_day_start);
    let shift = |s: i64| if s < bds { s + 86_400 } else { s };
    let now_adj = shift(i64::from(inews::taipei_seconds_of_day()));
    let picked: Vec<_> = rows
        .into_iter()
        .filter(|(t, secs, _)| news_script_core::search::air_time_in_window(t, &from, &to) && shift(*secs) <= now_adj)
        .collect();
    if picked.is_empty() {
        return Err(fail(format!("iNEWS {show} 節裡也還沒有 {from}～{to} 已播出的稿")));
    }
    let mut files = Vec::new();
    let mut names = Vec::new();
    for (t, _, story) in &picked {
        let fill = cfg.inews.fill_computed_time.then_some(t.as_str());
        files.push(news_script_core::inews::story_to_text(story, fill));
        names.push(story.title().to_string());
    }
    let file_names = news_script_core::inews::unique_file_names(&names);
    let files: Vec<(String, String)> = file_names.into_iter().zip(files).collect();
    let summary = import_texts(&files, &cfg).await;
    log(format!("[晚報] {reason}，改從 iNEWS {show} 節抓 {date} {from}～{to} 已播出的稿：{} 則", picked.len()));
    Ok(EveningRecordsDto {
        summary,
        picked: picked.len(),
        missing: Vec::new(),
        from,
        to,
        source: format!("iNEWS {show} 節"),
        fallback_reason: reason,
    })
}

#[derive(Serialize)]
struct LoadedStoryDto {
    summary: ImportSummaryDto,
    /// 卡片用的 iNEWS 識別：story key、版本、所屬節次。
    key: String,
    version: String,
    show: String,
    /// 從哪裡讀到的：「本地紀錄」或「iNEWS」。
    source: String,
}

/// 搜尋結果「載入成卡片」（v0.3.15）：先讀搜尋紀錄裡存的原文（這一輪 App 讀過的同一個
/// 版本），沒有才到 iNEWS 那一節只讀這一則。照一般匯入的規則分類，回傳一張卡片的資料。
/// 累積時間用搜尋清單上的播出時間補（稿件本身的 cume-time 常是空的）。
#[tauri::command]
async fn load_rundown_story(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    show: String,
    slug: String,
    id: String,
    version: String,
    air_time: String,
) -> Result<LoadedStoryDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let date = inews::broadcast_date(inews::taipei_now(), &cfg.inews.broadcast_day_start);
    let local = inews_search_dir().and_then(|dir| inews::read_search_story(&dir, date, &id, &version));
    let (story, key, story_version, source) = match local {
        Some(raw) => (news_script_core::inews::parse_nsml(&raw), id.clone(), version.clone(), "本地紀錄"),
        None => {
            let creds = inews_credentials()?;
            let shared = state.inews.clone();
            let inews_cfg = cfg.inews.clone();
            let (show2, id2, slug2) = (show.clone(), id.clone(), slug.clone());
            let found = tauri::async_runtime::spawn_blocking(move || {
                let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
                st.fetch_story(&inews_cfg, &creds, &show2, &id2, &slug2)
            })
            .await
            .map_err(|e| e.to_string())??;
            let Some((entry, story)) = found else {
                return Err(format!("本地沒有存到「{slug}」的原文，{show} 的 rundown 裡也已經找不到（可能被抽掉或搬到別節）。"));
            };
            (story, entry.story_key(), entry.version().to_string(), "iNEWS")
        }
    };
    let fill = (cfg.inews.fill_computed_time && !air_time.trim().is_empty()).then_some(air_time.trim());
    let text = news_script_core::inews::story_to_text(&story, fill);
    let file_name = news_script_core::inews::unique_file_names(&[story.title().to_string()]).remove(0);
    let summary = import_texts(&[(file_name, text)], &cfg).await;
    if let Some(dir) = inews_log_dir() {
        inews::append_log(&dir, &format!("[手動載入] {slug}（{show} {air_time}，{source}）"));
    }
    Ok(LoadedStoryDto { summary, key, version: story_version, show, source: source.to_string() })
}

/// 預列清單（v0.3.23）：`inews.prelist_queue`（預設 51新聞台.STORIES.LOCAL.APPR）最上面
/// 那一段 —— 從第一列往下、遇到第一個空白列就停 —— 裡 slug 以 4 碼時間結尾的稿。
#[derive(Serialize)]
struct PrelistDto {
    slug: String,
    style: String,
}

#[tauri::command]
async fn fetch_prelist(window: tauri::Window, state: tauri::State<'_, AppState>) -> Result<Vec<PrelistDto>, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let path = cfg.inews.prelist_queue.trim().to_string();
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let creds = inews_credentials()?;
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let (rows, trace) = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        st.read_top_block(&inews_cfg, &creds, &path)
    })
    .await
    .map_err(|e| e.to_string())??;
    let list: Vec<PrelistDto> = rows
        .into_iter()
        .filter(|(slug, _)| news_script_core::clean::slug_timecode(slug).is_some())
        .map(|(slug, style)| PrelistDto { slug, style })
        .collect();
    if let Some(dir) = inews_log_dir() {
        let names: Vec<&str> = list.iter().map(|p| p.slug.as_str()).collect();
        inews::append_log(&dir, &format!("[預列] 讀 {}：{} 則（{}）", cfg.inews.prelist_queue, list.len(), names.join("、")));
        inews::append_log(&dir, &format!("[預列] 讀取過程：{trace}"));
    }
    Ok(list)
}

// --- 開機自動啟動（v0.3.28）---
// 寫在目前使用者的 HKCU\...\Run，不需要系統管理員權限；更新安裝在同一個路徑，不用重設。
// 用 Windows 內建的 reg.exe，不另外加套件。
#[cfg(windows)]
const AUTOSTART_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const AUTOSTART_NAME: &str = "NewsScriptTool";

#[cfg(windows)]
fn reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output()
}

#[tauri::command]
fn get_autostart(window: tauri::Window) -> Result<bool, String> {
    require_main_window(&window)?;
    #[cfg(windows)]
    {
        let out = reg(&["query", AUTOSTART_KEY, "/v", AUTOSTART_NAME]).map_err(|e| e.to_string())?;
        Ok(out.status.success())
    }
    #[cfg(not(windows))]
    Ok(false)
}

#[tauri::command]
fn set_autostart(window: tauri::Window, enabled: bool) -> Result<(), String> {
    require_main_window(&window)?;
    #[cfg(windows)]
    {
        let out = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = format!("\"{}\"", exe.display());
            reg(&["add", AUTOSTART_KEY, "/v", AUTOSTART_NAME, "/t", "REG_SZ", "/d", &value, "/f"])
        } else {
            reg(&["delete", AUTOSTART_KEY, "/v", AUTOSTART_NAME, "/f"])
        }
        .map_err(|e| e.to_string())?;
        // 本來就沒有的時候刪除會失敗，當成功（結果一樣）。
        if !out.status.success() && enabled {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        if let Some(dir) = inews_log_dir() {
            inews::append_log(&dir, if enabled { "[設定] 開機自動啟動：開" } else { "[設定] 開機自動啟動：關" });
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("只支援 Windows".to_string())
    }
}

/// 前端的決策寫進決策紀錄（v0.3.15：未知樣式審查）。只收一行，太長就截斷。
#[tauri::command]
fn append_decision_log(window: tauri::Window, line: String) -> Result<(), String> {
    require_main_window(&window)?;
    let line: String = line.replace(['\r', '\n'], " ").trim().chars().take(500).collect();
    if line.is_empty() {
        return Ok(());
    }
    let dir = inews_log_dir().ok_or_else(|| "找不到紀錄資料夾路徑".to_string())?;
    inews::append_log(&dir, &line);
    Ok(())
}

/// 「開啟紀錄資料夾」：在檔案總管打開決策紀錄所在的資料夾（沒有就先建立）。
#[tauri::command]
fn open_inews_log_folder(window: tauri::Window) -> Result<String, String> {
    require_main_window(&window)?;
    let dir = inews_log_dir().ok_or_else(|| "找不到紀錄資料夾路徑".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立紀錄資料夾失敗：{e}"))?;
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(&dir).spawn().map_err(|e| format!("開啟資料夾失敗：{e}"))?;
    Ok(dir.display().to_string())
}

#[tauri::command]
async fn test_inews_connection(window: tauri::Window, state: tauri::State<'_, AppState>) -> Result<String, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).inews.clone();
    let creds = inews_credentials()?;
    tauri::async_runtime::spawn_blocking(move || inews::test_connection(&cfg, &creds))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct InewsCredentialStatus {
    has_credentials: bool,
    username: String,
}

#[tauri::command]
fn get_inews_credential_status(window: tauri::Window) -> Result<InewsCredentialStatus, String> {
    require_main_window(&window)?;
    Ok(match inews_credentials() {
        Ok(c) => InewsCredentialStatus { has_credentials: true, username: c.user },
        Err(_) => InewsCredentialStatus { has_credentials: false, username: String::new() },
    })
}

#[tauri::command]
fn set_inews_credentials(window: tauri::Window, username: String, password: String) -> Result<(), String> {
    require_main_window(&window)?;
    if username.trim().is_empty() || password.is_empty() {
        return Err("帳號和密碼都不能是空白".to_string());
    }
    let set = |user: &str, value: &str| {
        keyring::Entry::new(KEYRING_SERVICE, user).and_then(|e| e.set_password(value)).map_err(|e| e.to_string())
    };
    set(KEYRING_INEWS_USER, username.trim())?;
    set(KEYRING_INEWS_PASS, &password)
}

#[tauri::command]
fn clear_inews_credentials(window: tauri::Window, state: tauri::State<AppState>) -> Result<(), String> {
    require_main_window(&window)?;
    for user in [KEYRING_INEWS_USER, KEYRING_INEWS_PASS] {
        let entry = keyring::Entry::new(KEYRING_SERVICE, user).map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    // 下一輪要用新的帳密重新登入，不能沿用舊的連線。
    *state.inews.lock().unwrap_or_else(|p| p.into_inner()) = inews::InewsState::default();
    Ok(())
}

#[tauri::command]
async fn pick_folder(window: tauri::Window, app: tauri::AppHandle, start_dir: Option<String>) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut dialog = app.dialog().file();
    if let Some(dir) = start_dir.filter(|d| !d.trim().is_empty()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder(move |path| {
        let _ = tx.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked.map(|p| p.to_string()))
}

/// Permanently deletes every top-level `.txt` file in `folder` (not subfolders, and
/// not non-txt files) so re-running import on the same folder can't waste Gemini
/// tokens re-processing already-exported entries. Irreversible by design — the
/// frontend is expected to confirm with the user before calling this.
#[tauri::command]
fn clear_folder(window: tauri::Window, folder: String) -> Result<usize, String> {
    require_main_window(&window)?;
    let path = std::path::Path::new(&folder);
    if !path.is_dir() {
        return Err("找不到這個資料夾".to_string());
    }
    let mut deleted = 0usize;
    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        if p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("txt")) {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

#[tauri::command]
async fn save_text_file(
    window: tauri::Window,
    app: tauri::AppHandle,
    default_name: String,
    content: String,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name(&default_name)
        .add_filter("Text", &["txt"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let path = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    match path {
        Some(p) => {
            let path_buf = p.into_path().map_err(|e| e.to_string())?;
            std::fs::write(path_buf, content).map_err(|e| e.to_string())?;
            Ok(true)
        }
        None => Ok(false),
    }
}

// --- Settings: config file (non-secret) ---

#[tauri::command]
fn get_config(window: tauri::Window, state: tauri::State<AppState>) -> Result<Config, String> {
    require_main_window(&window)?;
    Ok(lock_or_recover(&state.config).clone())
}

fn save_config_inner(state: &tauri::State<AppState>, config: Config) -> Result<(), String> {
    // Fail loudly on a broken regex rather than silently accepting a config that
    // would make every future import's title extraction fail.
    regex::Regex::new(&config.filter.title_tag_pattern).map_err(|e| format!("標題標記樣式（regex）錯誤：{e}"))?;
    regex::Regex::new(&config.filter.title_tag_fallback_pattern)
        .map_err(|e| format!("標題標記備援樣式（regex）錯誤：{e}"))?;
    if config.inews.server.trim().is_empty() {
        return Err("iNEWS 伺服器不能是空白".to_string());
    }
    if config.inews.poll_seconds < 3 {
        return Err("iNEWS 自動刷新間隔至少 3 秒".to_string());
    }
    if chrono::NaiveTime::parse_from_str(config.inews.broadcast_day_start.trim(), "%H:%M").is_err() {
        return Err(format!("播出日分界「{}」格式錯誤，要寫成 HH:MM，例：02:00", config.inews.broadcast_day_start));
    }
    for (from, to) in &config.inews.slot_spans {
        if news_script_core::inews::show_start(from).is_none() || news_script_core::inews::show_start(to).is_none() {
            return Err(format!("跨節合併「{from}={to}」格式錯誤，要寫成 4 位數節次，例：1200=1400"));
        }
    }

    let path = config_path().ok_or_else(|| "找不到設定檔存放路徑".to_string())?;
    news_script_core::config::save_to_path(&config, &path).map_err(|e| e.to_string())?;
    *lock_or_recover(&state.config) = config;
    Ok(())
}

#[tauri::command]
fn save_config(window: tauri::Window, state: tauri::State<AppState>, config: Config) -> Result<(), String> {
    require_main_window(&window)?;
    save_config_inner(&state, config)
}

#[tauri::command]
fn reset_config(window: tauri::Window, state: tauri::State<AppState>) -> Result<Config, String> {
    require_main_window(&window)?;
    let mut default = Config::default();
    // 寫入目前版本號（非 0），避免下次開機重跑 migrate 把使用者還原後刪掉的預設項又補回來。
    news_script_core::config::migrate(&mut default);
    save_config_inner(&state, default.clone())?;
    Ok(default)
}

#[derive(Serialize)]
struct NormalizeResultDto {
    text: String,
    warnings: Vec<String>,
}

/// Runs the same punctuation pass import already applies, on text the user typed or
/// pasted by hand -- import-time normalization never touches anything edited after
/// the fact, so a manually filled-in body (a needs-manual-content entry, a rescued
/// filtered entry) would otherwise stay unnormalized forever.
#[tauri::command]
fn normalize_text(
    window: tauri::Window,
    state: tauri::State<AppState>,
    text: String,
    is_title: Option<bool>,
) -> Result<NormalizeResultDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config);
    let result = if is_title.unwrap_or(false) {
        news_script_core::punctuation::normalize_title(&text, &cfg.punctuation)
    } else {
        news_script_core::punctuation::normalize(&text, &cfg.punctuation)
    };
    Ok(NormalizeResultDto { text: result.text, warnings: result.warnings })
}

// --- Settings: Gemini API key (OS keyring, never written to the TOML config) ---

fn keyring_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| e.to_string())
}

fn api_key_from_keyring() -> Option<String> {
    keyring_entry().ok()?.get_password().ok().filter(|k| !k.trim().is_empty())
}

pub(crate) fn resolve_api_key() -> Option<String> {
    api_key_from_keyring().or_else(gemini::api_key_from_env)
}

#[derive(Serialize)]
struct ApiKeyStatus {
    has_key: bool,
    source: String, // "keyring" | "env" | "none"
}

#[tauri::command]
fn get_api_key_status(window: tauri::Window) -> Result<ApiKeyStatus, String> {
    require_main_window(&window)?;
    Ok(if api_key_from_keyring().is_some() {
        ApiKeyStatus { has_key: true, source: "keyring".into() }
    } else if gemini::api_key_from_env().is_some() {
        ApiKeyStatus { has_key: true, source: "env".into() }
    } else {
        ApiKeyStatus { has_key: false, source: "none".into() }
    })
}

#[tauri::command]
fn set_api_key(window: tauri::Window, key: String) -> Result<(), String> {
    require_main_window(&window)?;
    if key.trim().is_empty() {
        return Err("API key 不能是空白".to_string());
    }
    keyring_entry()?.set_password(key.trim()).map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_api_key(window: tauri::Window) -> Result<(), String> {
    require_main_window(&window)?;
    let entry = keyring_entry()?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

// --- Gemini keyword generation ---

#[derive(Deserialize)]
struct KeywordRequest {
    id: String,
    title: String,
    body: String,
}

#[derive(Serialize, Clone)]
struct KeywordProgress {
    done: usize,
    total: usize,
    current: String,
}

#[derive(Serialize)]
struct KeywordResult {
    id: String,
    keywords: Option<Vec<String>>,
    error: Option<String>,
}

fn build_gemini_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .expect("failed to build HTTP client")
}

fn resolve_gemini_config(state: &tauri::State<AppState>) -> Result<GeminiConfig, String> {
    let api_key = resolve_api_key()
        .ok_or_else(|| "尚未設定 Gemini API key，請到設定頁輸入。".to_string())?;
    let model = lock_or_recover(&state.config).gemini.model.clone();
    Ok(GeminiConfig { api_key, model })
}

#[tauri::command]
async fn generate_keywords(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    title: String,
    body: String,
    count: usize,
) -> Result<Vec<String>, String> {
    require_main_window(&window)?;
    let gemini_cfg = resolve_gemini_config(&state)?;
    let client = build_gemini_client();
    gemini::generate_keywords(&client, &gemini_cfg, &title, &body, count)
        .await
        .map_err(|e| e.to_string())
}

/// Runs sequentially (not in parallel) so a burst of requests doesn't trip Gemini's
/// rate limit; a single entry's failure is captured per-item, not raised to abort
/// the whole batch (spec: "單則失敗不中斷整批").
#[tauri::command]
async fn generate_keywords_batch(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    items: Vec<KeywordRequest>,
    count: usize,
) -> Result<Vec<KeywordResult>, String> {
    require_main_window(&window)?;
    let gemini_cfg = resolve_gemini_config(&state)?;
    let client = build_gemini_client();
    let total = items.len();
    let mut results = Vec::with_capacity(total);
    // Progress is derived from this loop, not from the API -- emitting it costs no
    // extra requests and therefore no extra tokens.
    for (idx, item) in items.into_iter().enumerate() {
        let _ = window.emit(
            "keyword-progress",
            KeywordProgress { done: idx, total, current: item.title.clone() },
        );
        let outcome = gemini::generate_keywords(&client, &gemini_cfg, &item.title, &item.body, count).await;
        results.push(match outcome {
            Ok(keywords) => KeywordResult { id: item.id, keywords: Some(keywords), error: None },
            Err(e) => KeywordResult { id: item.id, keywords: None, error: Some(e.to_string()) },
        });
    }
    let _ = window.emit(
        "keyword-progress",
        KeywordProgress { done: total, total, current: String::new() },
    );
    Ok(results)
}

#[derive(Deserialize)]
struct GroupKeywordRequest {
    id: String,
    header: String,
    titles: Vec<String>,
}

#[derive(Serialize)]
struct GroupKeywordResult {
    id: String,
    keywords: Option<Vec<String>>,
    error: Option<String>,
}

/// 晚報: one request per group, each returning `count` keywords for the whole group
/// (its hashtag line) -- 9 stories in 2 groups cost 2 requests. Sequential for
/// the same rate-limit reason as `generate_keywords_batch`; one group failing does
/// not stop the others.
#[tauri::command]
async fn generate_group_keywords(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    groups: Vec<GroupKeywordRequest>,
    count: usize,
) -> Result<Vec<GroupKeywordResult>, String> {
    require_main_window(&window)?;
    let gemini_cfg = resolve_gemini_config(&state)?;
    let client = build_gemini_client();
    let total = groups.len();
    let mut results = Vec::with_capacity(total);
    for (idx, group) in groups.into_iter().enumerate() {
        let _ = window.emit(
            "keyword-progress",
            KeywordProgress { done: idx, total, current: format!("第 {} 組", idx + 1) },
        );
        let outcome =
            gemini::generate_group_keywords(&client, &gemini_cfg, &group.header, &group.titles, count).await;
        results.push(match outcome {
            Ok(words) => GroupKeywordResult { id: group.id, keywords: Some(words), error: None },
            Err(e) => GroupKeywordResult { id: group.id, keywords: None, error: Some(e.to_string()) },
        });
    }
    let _ = window.emit("keyword-progress", KeywordProgress { done: total, total, current: String::new() });
    Ok(results)
}

// --- Phase 5: collaboration-tool webview + slug matching ---

#[derive(Serialize)]
struct MatchResultDto {
    slug: String,
    status: String, // "to_cut" | "in_doc" | "keep_refresh" | "removed"
    matched_line: Option<String>,
    /// 前一天段落裡 slug 和標題都相同：前一天已上傳的重播。
    cross_day: bool,
    /// 預列區的 (X) 稿（v0.3.23）：status 照 keep_refresh 寫入，slug 前面加 (X)。
    prelisted: bool,
    /// `status == "in_doc"` 且文件命中行屬於本節次的寫入紀錄（非較早節次重播、非未到時間的 `(抓18)`）。
    same_show_in_doc: bool,
}

/// 比對時用的日期段落。
#[derive(Serialize)]
struct CompareDayDto {
    /// 今天（播出日）的 MMDD。
    today: String,
    /// 文件裡已經有今天的日期分隔線。
    today_found: bool,
    /// 今天的分隔線不存在、而且開了自動補上時，寫入前要先寫的那一行。
    header_to_add: Option<String>,
    /// 文件裡找不到任何日期分隔線（退回掃整份）等情況的警告。
    warning: Option<String>,
    /// 有開跨天比對、卻找不到前一天的日期段落：前一天的重播會被當新稿，
    /// 這一輪不自動寫入，改成等確認（v0.3.5）。
    hold_auto_write: bool,
    /// 今天的段落還沒有或是空的：第一次寫入時要補預列清單（v0.3.23）。
    prelist_wanted: bool,
    /// 協作文件剛大量變動，還要等幾秒才寫入（v0.3.29）；0 = 不用等。
    bulk_hold_seconds: u64,
}

#[derive(Serialize)]
struct CompareDto {
    results: Vec<MatchResultDto>,
    day: CompareDayDto,
}

#[tauri::command]
async fn open_collab_window(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let configured_room = lock_or_recover(&state.config).inews.collab_room.clone();
    let target_url = build_collab_url(&configured_room)?;
    let target_room = collab_url_room(&target_url);
    if let Some(w) = app.get_webview_window(COLLAB_WINDOW_LABEL) {
        let current_room = w.url().ok().map(|u| collab_url_room(&u)).unwrap_or_default();
        if current_room != target_room {
            if let Some(dir) = inews_log_dir() {
                let display = if target_room.is_empty() { DEFAULT_COLLAB_ROOM } else { target_room.as_str() };
                inews::append_log(&dir, &format!("[協作] 協作視窗切換房間 → {display}"));
            }
            let persist_js = if target_room.is_empty() {
                "try { localStorage.removeItem('collabWordRoom'); } catch (e) { console.warn(e); }".to_string()
            } else {
                format!(
                    "try {{ localStorage.setItem('collabWordRoom', {}); }} catch (e) {{ console.warn(e); }}",
                    serde_json::to_string(&target_room).unwrap_or_else(|_| "\"\"".into())
                )
            };
            let _ = w.eval(&persist_js);
            w.navigate(target_url).map_err(|e| e.to_string())?;
        }
        w.show().map_err(|e| e.to_string())?;
        w.set_focus().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    *lock_or_recover(&app.state::<AppState>().collab_page) =
        CollabPage { opened_at: Some(std::time::Instant::now()), ..Default::default() };
    if let Some(dir) = inews_log_dir() {
        let display = if target_room.is_empty() { DEFAULT_COLLAB_ROOM } else { target_room.as_str() };
        inews::append_log(
            &dir,
            &format!(
                "[協作] 開啟協作工具視窗（房間 {display}，WebView2 {}，App {}）",
                webview_version_text(),
                app.package_info().version
            ),
        );
    }
    let reset_file = collab_cache_reset_file().filter(|f| f.exists());
    let mut builder = tauri::WebviewWindowBuilder::new(&app, COLLAB_WINDOW_LABEL, tauri::WebviewUrl::External(target_url));
    if let Some(f) = &reset_file {
        builder = builder.initialization_script(COLLAB_CLEAR_CACHE_SCRIPT);
        let why = std::fs::read_to_string(f).unwrap_or_default();
        if let Some(dir) = inews_log_dir() {
            inews::append_log(&dir, &format!("[協作] 開頁前清掉協作工具本機快取（{}）", why.trim()));
        }
    }
    builder
        .title("同事協作工具")
        .inner_size(1100.0, 800.0)
        // 守門員（tools/collab-guard）每次載入都注入：App 的協作視窗是獨立的 WebView，
        // 沒有竄改猴（v0.3.15）。只內嵌同一份檔案，不另外維護一份。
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
    // 腳本已經掛在這個視窗上（守門員重整也帶著，靠 sessionStorage 只清一次）；旗標用掉
    if let Some(f) = reset_file {
        if let Err(e) = std::fs::remove_file(&f) {
            if let Some(dir) = inews_log_dir() {
                inews::append_log(&dir, &format!("[錯誤] 清快取旗標刪不掉，下次開協作視窗會再清一次：{e}"));
            }
        }
    }
    Ok(true)
}

/// Called by the script we `eval` into the collab webview once it has collected
/// the outline text; delivers it to whichever `compare_with_collab_doc` call is
/// currently waiting.
#[tauri::command]
fn receive_scraped_text(
    window: tauri::Window,
    state: tauri::State<AppState>,
    text: Result<String, String>,
    id: Option<u64>,
) {
    if window.label() != COLLAB_WINDOW_LABEL {
        return;
    }
    // The connectivity probe pings this command to test the IPC path; that ping must
    // never be handed to a real scrape that happens to be in flight.
    if matches!(&text, Ok(t) if t == "__PROBE_PING__") {
        return;
    }
    let mut slot = lock_or_recover(&state.scrape_reply);
    // 編號對不上就丟掉：遲到的回覆（上一個操作逾時後才送達）絕不能交給正在等的那個
    // 操作，不然比對會拿到寫入的結果、寫入會拿到比對的結果。
    match slot.as_ref() {
        Some((waiting, _)) if Some(*waiting) == id => {}
        _ => return,
    }
    if let Some((_, tx)) = slot.take() {
        let _ = tx.send(text);
    }
}

/// Reads the WHOLE document via the Quill instance rather than the sidebar outline.
///
/// The outline is built from `quill.root.querySelectorAll("h1, h2, h3")`, so it only
/// ever lists heading-formatted lines. Anything inserted as plain text -- including
/// everything this app writes -- is invisible there, which made comparison silently
/// miss entries that were demonstrably already in the doc. `getText()` returns every
/// line regardless of formatting, which is also the flat text spec §6 assumes.
/// 協作工具守門員（竄改猴腳本），原封不動注入 App 的協作視窗。開頭的 `==UserScript==`
/// 表頭只是註解；腳本自己會看頁面上有沒有編輯器才啟動。
const COLLAB_GUARD_SCRIPT: &str = include_str!("../../../tools/collab-guard/collab-guard.user.js");

/// 開協作視窗前清掉小幫手在這台的本機快取（IndexedDB，v0.4.3）。
///
/// 12/09 白畫面的原因（另一台錄 trace、離線重播證實）：y-indexeddb 開頁時把本機舊快取（快照＋一百多筆
/// 增量）放進同一個 Yjs 交易套用，收尾的格式清理對每個被刪節點走過整段墓碑（文件有約 64 萬個墓碑），
/// 平方級、主執行緒卡好幾分鐘：畫面不畫、App 的 eval 和守門員都排不進去。同一台用 Edge 正常是因為
/// Edge 的快取是新的。清掉後頁面直接從伺服器快照載入（實測套用 0.7 秒）。
///
/// 只在旗標檔在時注入（健康檢查判定卡住、或使用者按「清除協作工具快取並重開」）。document start 就跑，
/// 比頁面的 module 早；`deleteDatabase` 排在 y-indexeddb 的 `open` 前面，`open` 會等刪除完成。
/// 同一個視窗只清一次（守門員自動重整後不再清）。房間名稱照小幫手頁面的算法。
const COLLAB_CLEAR_CACHE_SCRIPT: &str = r#"
(function () {
  try {
    if (sessionStorage.getItem("nstCollabCacheCleared")) return;
    sessionStorage.setItem("nstCollabCacheCleared", String(Date.now()));
  } catch (e) {
    console.warn("[App] 讀不到 sessionStorage，照樣清快取", e);
  }
  var prefix = "collab-word-helper4:";
  var fallback = "helper4-blank-room-20260724";
  var room = new URLSearchParams(location.search).get("room");
  try { room = room || localStorage.getItem("collabWordRoom"); } catch (e) { console.warn("[App] 讀不到 localStorage", e); }
  var norm = String(room || fallback).trim().replace(/\s+/g, "-").replace(/[^\w一-龥-]/g, "") || fallback;
  function drop(name) {
    var req = indexedDB.deleteDatabase(name);
    req.onsuccess = function () { console.info("[App] 已清除協作工具本機快取", name); };
    req.onerror = function () { console.warn("[App] 清除協作工具本機快取失敗", name, req.error); };
    req.onblocked = function () { console.warn("[App] 清除快取被擋住（還有別的連線）", name); };
  }
  drop(prefix + norm);
  // 房間名稱算錯也不漏：同一個前綴的都清（非同步，通常也比頁面的 module 早）
  if (indexedDB.databases) {
    indexedDB.databases().then(function (list) {
      list.forEach(function (d) { if (d.name && d.name.indexOf(prefix) === 0 && d.name !== prefix + norm) drop(d.name); });
    }, function (e) { console.warn("[App] 列不出 IndexedDB", e); });
  }
})();
"#;

/// 下次開協作視窗要先清快取的旗標檔（跟 inews-session.json 同資料夾）：App 重開也記得。
fn collab_cache_reset_file() -> Option<std::path::PathBuf> {
    inews_state_file().map(|p| p.with_file_name("collab-cache-reset"))
}

/// 清協作工具本機快取並重開（v0.4.3）：放旗標、關掉協作視窗（卡住的頁面跟著結束）。
/// 前端接著呼叫 `open_collab_window`，開頁前就清。`reason` 記進決策紀錄。
#[tauri::command]
async fn collab_reset_cache(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    reason: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    let file = collab_cache_reset_file().ok_or("找不到 App 的資料夾")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    }
    std::fs::write(&file, &reason).map_err(|e| format!("寫不進 {}：{e}", file.display()))?;
    // 跟讀文件、寫入錯開；頁面真的卡住時它們 10 秒就逾時了
    let _turn = tokio::time::timeout(std::time::Duration::from_secs(15), state.collab_turn.lock())
        .await
        .map_err(|_| "協作工具正忙，等一下再試".to_string())?;
    if let Some(w) = app.get_webview_window(COLLAB_WINDOW_LABEL) {
        w.destroy().map_err(|e| format!("關不掉協作工具視窗：{e}"))?;
    }
    Ok(())
}

/// 守門員在 App 協作視窗裡的設定（v0.3.32，守門員 1.4.0）：專用視窗縮小時也補讀 ——
/// 「背景分頁不補」是為了 Chrome 節流的分頁，App 的協作視窗縮小了照樣要給 App 讀。
/// 2.0.0：autoFollowRoomMove 讓 App 協作視窗收到舊房 [MOVED:新房名] 通知時自動跟隨切換。
const COLLAB_GUARD_CONFIG_SCRIPT: &str =
    "window.__collabGuardConfig = { backfillWhenHidden: true, autoFollowRoomMove: true };";

/// 協作視窗裡記下使用者最後一次操作的時間（v0.3.15，操作中暫停用）。
const COLLAB_ACTIVITY_SCRIPT: &str = r#"
(function () {
  var mark = function () { window.__nstLastInputAt = Date.now(); };
  ['keydown', 'input', 'mousedown', 'wheel', 'paste', 'touchstart'].forEach(function (t) {
    window.addEventListener(t, mark, true);
  });
})();
"#;

/// 回報協作視窗多久沒有操作（秒）；開了之後都沒操作過回一個很大的數。
const COLLAB_IDLE_SCRIPT: &str = r#"
(function () {
  var t = window.__nstLastInputAt || 0;
  var secs = t ? Math.floor((Date.now() - t) / 1000) : 999999;
  // 守門員 1.5.0：卡在待同步而自動重整過，就把那次的紀錄一起帶回來（讀走就清掉）。
  var out = String(secs);
  var g = window.__collabGuard;
  // 守門員 1.6.0：最後一次看到「已同步」、最後一次推送成功的時間（毫秒），給「被刪除不重寫」判斷。
  // 守門員 2.0.0：第 4 欄帶目前房間名稱，讓 App 在協作視窗跟隨搬家時同步更新設定。
  if (g && (g.syncedAt || g.pushedAt || g.room)) {
    out += ',' + (g.syncedAt || 0) + ',' + (g.pushedAt || 0) + ',' + (g.room || '');
  }
  if (g && g.autoReload) {
    out += '|' + JSON.stringify(g.autoReload);
    g.autoReload = null;
  }
  if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
    window.__TAURI__.core.invoke('receive_scraped_text', { text: { Ok: out }, id: window.__nstReqId })
      .catch(function () {});
  }
})();
"#;

/// `collab_idle_seconds` 回給前端的東西。`synced_at`／`pushed_at` 是守門員 1.6.0 起才有的
/// 毫秒時間：最後一次看到「已同步」、最後一次推送成功；舊守門員或問不到時是 None。
#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct CollabIdle {
    idle: Option<u64>,
    synced_at: Option<u64>,
    pushed_at: Option<u64>,
    room: Option<String>,
}

/// `COLLAB_IDLE_SCRIPT` 的回覆：`秒數[,已同步時間,推送時間[,房間名稱]]`，後面可能接 `|守門員自動重整紀錄(JSON)`
/// （v0.3.42 起有自動重整紀錄，1.6.0 起有兩個時間，2.0.0 起有房間名稱）。
fn split_idle_reply(text: &str) -> (CollabIdle, Option<String>) {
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
    (CollabIdle { idle, synced_at, pushed_at, room }, report)
}

/// 守門員卡在「待同步」自動重整的那一行決策紀錄（v0.3.42）。11/20 App 寫進去的稿別人看不到，
/// 要手動重整協作視窗才推上去；現在守門員會自己重整，這行讓事後查得到。
fn auto_reload_log_line(report: &str) -> String {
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

#[cfg(test)]
mod idle_reply_tests {
    use super::*;

    #[test]
    fn the_idle_reply_carries_the_guard_auto_reload_report() {
        assert_eq!(split_idle_reply("42"), (CollabIdle { idle: Some(42), ..Default::default() }, None));
        let (secs, report) = split_idle_reply(r#"5|{"at":"2026-11-20T09:10:00.000Z","status":"待同步 3 筆","seconds":61,"lastPushAgo":75}"#);
        assert_eq!(secs.idle, Some(5));
        let line = auto_reload_log_line(&report.unwrap());
        assert!(line.starts_with("[重整] 協作視窗卡在「待同步 3 筆」61 秒"), "{line}");
        assert!(line.contains("上次推送 75 秒前"), "{line}");
        // 壞掉的 JSON 也要記一行，不能讓紀錄消失。
        assert!(auto_reload_log_line("not json").starts_with("[重整]"));
    }

    #[test]
    fn idle_reply_and_collab_url_handle_room_names() {
        let (st, _) = split_idle_reply("12,1000,2000,helper4-20261217");
        assert_eq!(st.idle, Some(12));
        assert_eq!(st.synced_at, Some(1000));
        assert_eq!(st.pushed_at, Some(2000));
        assert_eq!(st.room.as_deref(), Some("helper4-20261217"));

        assert_eq!(normalize_collab_room(" helper4 2026/12/17 "), "helper4-20261217");
        let u_def = build_collab_url("").unwrap();
        assert_eq!(u_def.as_str(), format!("{COLLAB_URL}?room={DEFAULT_COLLAB_ROOM}"));
        assert_eq!(collab_url_room(&u_def), "");
        assert_eq!(build_collab_url(DEFAULT_COLLAB_ROOM).unwrap().as_str(), u_def.as_str());
        let u = build_collab_url("helper4-20261217").unwrap();
        assert_eq!(collab_url_room(&u), "helper4-20261217");
    }

    #[test]
    fn the_idle_reply_carries_the_guard_sync_times() {
        // 守門員 1.6.0：秒數後面接「已同步時間,推送時間」，可能再接自動重整紀錄。
        let (idle, report) = split_idle_reply("7,1795000001000,1795000000500");
        assert_eq!(idle, CollabIdle { idle: Some(7), synced_at: Some(1795000001000), pushed_at: Some(1795000000500), room: None });
        assert_eq!(report, None);
        let (idle, report) = split_idle_reply(r#"3,1795000001000,0|{"status":"待同步 1 筆"}"#);
        assert_eq!(idle, CollabIdle { idle: Some(3), synced_at: Some(1795000001000), pushed_at: None, room: None });
        assert!(report.unwrap().contains("待同步"));
    }
}

/// 操作中暫停（v0.3.15）：協作視窗多久沒有操作（秒）。沒開協作視窗、別的協作操作正在
/// 進行、或 3 秒內問不到，都回空的（當作沒在操作），不排隊等，免得拖慢每一輪。
/// 順便帶回守門員的同步時間（1.6.0，`CollabIdle`）。
#[tauri::command]
async fn collab_idle_seconds(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<CollabIdle, String> {
    require_main_window(&window)?;
    if app.get_webview_window(COLLAB_WINDOW_LABEL).is_none() {
        return Ok(CollabIdle::default());
    }
    let Ok(_turn) = state.collab_turn.try_lock() else { return Ok(CollabIdle::default()) };
    match tokio::time::timeout(std::time::Duration::from_secs(3), eval_in_collab_locked(&app, &state, COLLAB_IDLE_SCRIPT)).await {
        Ok(Ok(text)) => {
            let (idle, report) = split_idle_reply(&text);
            if let (Some(line), Some(dir)) = (report.as_deref().map(auto_reload_log_line), inews_log_dir()) {
                inews::append_log(&dir, &line);
            }
            Ok(idle)
        }
        _ => Ok(CollabIdle::default()),
    }
}

const SCRAPE_SCRIPT: &str = r#"
(function() {
  function send(payload) {
    if (!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke)) {
      console.error('[news-script-tool] window.__TAURI__.core.invoke unavailable in collab webview.', payload);
      return;
    }
    window.__TAURI__.core.invoke('receive_scraped_text', { text: payload, id: window.__nstReqId })
      .catch((e) => console.error('[news-script-tool] receive_scraped_text invoke rejected', e));
  }
  try {
    // 文件還沒讀完（新開或剛自動重整，停在「正在載入共同文章」）或沒連上時，讀到的是
    // 不完整的文件：拿去比對會把已經寫過的稿當成沒寫，重複寫入。回 [未就緒]，前端
    // 這一輪先跳過，下一輪再試，不停掉自動刷新（v0.3.15）。狀態文字在編輯器外面，
    // 文件內容裡剛好有這幾個字不算。
    var notReady = ['正在載入共同文章', '連線中', '離線'];
    var nodes = document.querySelectorAll('span, div, small, p');
    for (var i = 0; i < nodes.length; i++) {
      var n = nodes[i];
      if (n.children.length || (n.closest && n.closest('.ql-editor'))) continue;
      var t = (n.textContent || '').trim();
      for (var j = 0; j < notReady.length; j++) {
        if (t.indexOf(notReady[j]) === 0) {
          send({ Err: '[未就緒] 協作工具顯示「' + t + '」，文件還沒讀完或沒連上，這一輪先不比對、不寫入。' });
          return;
        }
      }
    }
    // 守門員開頁補讀還沒完成（v0.3.32）：頁面顯示的可能是本機快取的舊內容，「已同步」也
    // 不可靠（11/17 停在前一晚的內容 45 分鐘）。跟上面一樣回 [未就緒]，這一輪先跳過。
    var g = window.__collabGuard;
    if (g && g.coldBackfillDone === false) {
      // 等太久（1.4.1 起補讀有 60 秒逾時、30 秒後重試）：講清楚等了多久、要怎麼辦（v0.3.33）。
      var mins = g.coldRequestedAt ? Math.floor((Date.now() - g.coldRequestedAt) / 60000) : 0;
      var tail = mins >= 3
        ? '已經等了 ' + mins + ' 分鐘（試了 ' + (g.coldAttempts || 0) + ' 次' + (g.coldLastError ? '，上次：' + g.coldLastError : '') + '），請在協作視窗按 F5 重新整理。'
        : '這一輪先不比對、不寫入。';
      send({ Err: '[未就緒] 守門員還在補讀整份協作文件（開頁時顯示的可能是舊的快取），' + tail });
      return;
    }
    if (typeof Quill === 'undefined' || !Quill.find) {
      send({ Err: '協作工具頁面上找不到 Quill，無法讀取文件內容。' });
      return;
    }
    var container = document.querySelector('#editor');
    if (!container) { send({ Err: '找不到編輯器容器 #editor。' }); return; }
    var q = Quill.find(container);
    if (!q || typeof q.getText !== 'function') {
      send({ Err: '取不到 Quill 編輯器實例，無法讀取文件內容。' });
      return;
    }
    var text = q.getText();
    if (!text || !text.trim()) {
      send({ Err: '協作工具文件目前是空的，請確認已經連上房間且文件已同步完成。' });
      return;
    }
    send({ Ok: text });
  } catch (e) {
    send({ Err: String(e) });
  }
})();
"#;

/// Probes the collab webview WITHOUT relying on the IPC bridge: the injected script
/// reports its findings by writing into `document.title`, which Rust can read back
/// directly. This distinguishes the three failure modes a plain timeout can't tell
/// apart -- eval never ran, `window.__TAURI__` isn't exposed on the remote origin,
/// or the DOM selector matched nothing.
#[tauri::command]
async fn diagnose_collab_bridge(window: tauri::Window, app: tauri::AppHandle) -> Result<String, String> {
    require_main_window(&window)?;
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗，請先點「開啟協作工具」。".to_string())?;

    // Readback goes through `location.hash`, which Rust can observe via `url()`.
    // `document.title` is NOT usable here: a Tauri window's native title is set by us
    // at build time and does not track the page's `document.title`, so reading it back
    // would report "no change" even when the script ran fine. Setting a hash triggers
    // no navigation, no network request, and no document mutation, so the colleague's
    // live doc is untouched.
    // Phase 2 of the probe actually attempts the `invoke` that the real scraper relies
    // on, and reports whether the promise resolved or rejected -- that rejection reason
    // is the one thing a plain timeout can never show us.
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
    // 等 10 秒（跟實際寫入一樣）；以前只等 2 秒，頁面還在載入就會誤判。
    let found = probe_collab_by_hash(&collab, probe, 100).await?;
    let env = collab_env_line(&app);
    match found {
        Some(t) => Ok(format!("{t}｜{env}")),
        None => Err(format!(
            "協作頁面沒有回應：注入的腳本 10 秒內沒有執行，通常是頁面忙碌（被這台的協作工具本機快取卡住），可以按「清除協作快取並重開」。{env}"
        )),
    }
}

/// 在協作視窗跑一段會呼叫 `report(s)` 的腳本，靠 `location.hash` 把結果讀回來（不經過 IPC，
/// 所以 `__TAURI__` 壞掉也讀得到）。`tries` × 100 ms 內沒回來＝腳本沒跑（None）。讀完把 hash 清掉。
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
        if let Some(frag) = collab.url().ok().and_then(|u| u.fragment().map(str::to_string)) {
            if let Some(rest) = frag.strip_prefix("PROBE-") {
                found = Some(percent_decode(rest));
                break;
            }
        }
    }
    // Clear the probe hash again so the page is left as we found it.
    let _ = collab.eval("history.replaceState(null, '', location.pathname + location.search);");
    Ok(found)
}

/// 協作視窗的網頁載入到哪（v0.4.2）：別台電腦協作視窗一片白、Edge 卻打得開小幫手，
/// 光看「逾時」分不出是沒載完、一直重載還是載完但空白。開視窗時歸零，`on_page_load` 累加。
#[derive(Default)]
struct CollabPage {
    opened_at: Option<std::time::Instant>,
    started: u32,
    finished: u32,
    host: String,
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
        if pg.host.is_empty() { String::new() } else { format!("｜{}", pg.host) }
    )
}

/// 協作視窗健康檢查（v0.4.2）：開視窗 20 秒後前端問一次，白畫面就提醒並記進決策紀錄。
/// `probe` 是 null＝頁面上的腳本 5 秒內沒有回應。判斷和文字在 logic.js `collabHealthView`。
#[tauri::command]
async fn collab_health(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗".to_string())?;
    // 跟讀文件、寫入錯開；它們最多佔 10 秒。
    let _turn = tokio::time::timeout(std::time::Duration::from_secs(15), state.collab_turn.lock())
        .await
        .map_err(|_| "協作工具正忙，這次先不檢查".to_string())?;
    let body = r#"
      try {
        var text = ((document.body && document.body.innerText) || '').trim().length;
        report(JSON.stringify({ ready: document.readyState, text: text,
          editor: !!document.querySelector('.ql-editor'), guard: !!window.__collabGuard }));
      } catch (e) { report(JSON.stringify({ error: String(e) })); }
    "#;
    let probe = probe_collab_by_hash(&collab, body, 50)
        .await?
        .map(|t| serde_json::from_str::<serde_json::Value>(&t).unwrap_or(serde_json::json!({ "error": t })));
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

fn parse_broadcast_day_start_secs(hhmm: &str) -> i64 {
    let mut parts = hhmm.trim().split(':');
    let h: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(2);
    let m: i64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    (h * 3600 + m * 60).clamp(0, 86_399)
}

/// Minimal percent-decoder for the probe's `encodeURIComponent` payload, so the
/// rejection reason comes back readable instead of as `%E5%...` noise.
fn percent_decode(s: &str) -> String {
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

/// Scrapes the collab doc and hands back the raw text so it can be saved as a TXT
/// for eyeballing, without running any matching. Used to confirm step 1 (can we even
/// read the doc?) independently of the slug-matching logic.
#[tauri::command]
async fn export_collab_text(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    require_main_window(&window)?;
    scrape_collab_text(&app, &state).await
}

/// Runs `script` inside the collab webview and waits for it to report back through
/// `receive_scraped_text`. Every script passed here must call that command on both
/// its success and failure paths, otherwise this call can only end in a timeout.
async fn eval_in_collab_and_wait(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    script: &str,
) -> Result<String, String> {
    let _turn = collab_turn(state).await?;
    eval_in_collab_locked(app, state, script).await
}

/// 取得「協作操作」的排隊權。
///
/// 一次只跑一個協作操作：讀文件／寫入／校正共用同一條回覆通道，不排隊就會互搶。
/// 等不到就回報錯誤，不要無限等 —— tokio 的 Mutex 不可重入，萬一哪天有人把兩個協作
/// 操作寫成巢狀就會自己鎖死自己，那會是沒有任何訊息的永久卡住。
async fn collab_turn<'a>(
    state: &'a tauri::State<'_, AppState>,
) -> Result<tokio::sync::MutexGuard<'a, ()>, String> {
    match tokio::time::timeout(std::time::Duration::from_secs(30), state.collab_turn.lock()).await {
        Ok(guard) => Ok(guard),
        Err(_) => Err("另一個協作操作還在進行中（等了 30 秒）。請等它跑完再試；一直出現請回報。".to_string()),
    }
}

/// 真正做事的那一半，**呼叫前必須已經持有 `collab_turn`**。
///
/// 需要「讀文件 → 判斷 → 寫入」不被別人插隊的流程（例如寫入前的最後確認）就連續呼叫
/// 這個，整段只佔一次排隊權。直接呼叫 `eval_in_collab_and_wait` 會重新排隊，中間就有
/// 別的操作插進來的空隙。
async fn eval_in_collab_locked(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    script: &str,
) -> Result<String, String> {
    let collab = app
        .get_webview_window(COLLAB_WINDOW_LABEL)
        .ok_or_else(|| "還沒開啟協作工具視窗，請先點「開啟協作工具」。".to_string())?;

    let id = NEXT_COLLAB_REQUEST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = tokio::sync::oneshot::channel();
    *lock_or_recover(&state.scrape_reply) = Some((id, tx));

    // 注入的腳本用 `window.__nstReqId` 把編號原封帶回來。
    collab
        .eval(&format!("window.__nstReqId = {id};\n{script}"))
        .map_err(|e| e.to_string())?;

    match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
        Ok(Ok(Ok(text))) => Ok(text),
        Ok(Ok(Err(e))) => Err(e),
        Ok(Err(_)) => Err("與協作工具溝通時發生內部錯誤（channel closed）。".to_string()),
        Err(_) => {
            *lock_or_recover(&state.scrape_reply) = None;
            Err(COLLAB_EVAL_TIMEOUT.to_string())
        }
    }
}

const COLLAB_EVAL_TIMEOUT: &str = "逾時（10 秒）。請按「診斷協作連線」查看實際原因。";

/// 寫入腳本的錯誤轉成給前端的訊息（#10）。腳本是同步寫完才回覆的，回覆逾時的時候
/// 文件多半已經寫進去了：不能當成「寫入失敗」停掉自動刷新，改回 `[未就緒]`，前端把稿
/// 留著，下一輪重新比對文件——已經寫進去的會被認成「已在文件」，沒寫進去的照常再寫。
fn append_error_for_frontend(e: &str) -> String {
    if e == COLLAB_EVAL_TIMEOUT {
        "[未就緒] 寫入腳本已送出，但 10 秒內沒收到協作視窗的回覆，稿子可能已經寫進文件。下一輪會重新讀文件確認，不會重複寫。".to_string()
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod append_error_tests {
    use super::*;

    #[test]
    fn a_write_reply_timeout_is_not_a_failure_that_stops_auto_refresh() {
        // 逾時 → [未就緒]：前端 isCollabNotReady 會把稿留著、不停自動刷新。
        let msg = append_error_for_frontend(COLLAB_EVAL_TIMEOUT);
        assert!(msg.starts_with("[未就緒]"), "{msg}");
        // 其他錯誤（例如沒有 Quill）照舊原樣回傳，前端照舊停掉自動刷新。
        assert_eq!(append_error_for_frontend("找不到編輯器"), "找不到編輯器");
    }
}

async fn scrape_collab_text(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
) -> Result<String, String> {
    eval_in_collab_and_wait(app, state, SCRAPE_SCRIPT).await
}

/// 寫入、時間校正腳本共用的開頭（AUDIT_REPORT #13；改這裡兩支腳本一起變，
/// `app/tests/fake-quill.html` 的 golden test 會跑兩支）。放在 `(function() {` 裡面。
///
/// - `send(payload)`：把 `{ Ok }`／`{ Err }` 連同 `window.__nstReqId` 帶回 App。
/// - `findQuill(action, method)`：找編輯器；找不到就回錯誤並回 null。頁面把 Quill 實例放在
///   模組範圍的 const 裡，`window` 拿不到，只能用 `Quill.find()` 從 `#editor` 找。
/// - `nudgePush()`：協作工具的同步有一道閘門，只在 `bootstrapFinalized` 亮起時才排程上傳，
///   沒亮就把改動堆在記憶體裡、而且不會再重試 —— 那一頁變成只收不發，外觀完全正常。它另外
///   有一條不看那道閘門的「離開前補送」，掛在 window 的 pagehide 上，而那個監聽器不檢查事件
///   是不是真的來自瀏覽器。所以每次改完就補送一個 pagehide，把內容立刻推上伺服器。它的補送
///   有 48,000 字元上限、超過就靜默放棄，所以這不是根治；根治要請工具作者把上傳解開那道閘門。
const COLLAB_EDIT_PRELUDE: &str = r#"
      function send(payload) {
        if (!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke)) return;
        window.__TAURI__.core.invoke('receive_scraped_text', { text: payload, id: window.__nstReqId })
          .catch(function(e) { console.error('[news-script-tool] reply failed', e); });
      }
      function findQuill(action, method) {
        if (typeof Quill === 'undefined' || !Quill.find) {
          send({ Err: '協作工具頁面上找不到 Quill，無法' + action + '。' });
          return null;
        }
        var container = document.querySelector('#editor');
        if (!container) { send({ Err: '找不到編輯器容器 #editor。' }); return null; }
        var q = Quill.find(container);
        if (!q || typeof q[method] !== 'function') {
          send({ Err: '取不到 Quill 編輯器實例，無法' + action + '。' });
          return null;
        }
        return q;
      }
      function nudgePush() {
        try { window.dispatchEvent(new Event('pagehide')); }
        catch (nudgeErr) { console.warn('[news-script-tool] pagehide nudge failed', nudgeErr); }
      }"#;

/// Appends `text` to the bottom of the shared doc, mirroring the collab tool's own
/// `appendNotepadTextToArticle`: insert at `getLength() - 1`, separated by a blank
/// line, with source `"user"` so the QuillBinding propagates it through Yjs to the
/// server and every other connected editor. Nothing existing is replaced or deleted.
///
/// The page keeps its Quill instance in a module-scoped `const`, so it is not
/// reachable via `window`; `Quill.find()` on the editor container is what gets us a
/// handle on it.
fn build_append_script(text: &str) -> String {
    let payload = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
    (function() {{
{prelude}
      try {{
        // 告訴守門員接下來的畫面變動是 App 自己寫的，不算「別人的更新有顯示」（v0.3.32）。
        window.__collabGuardIgnoreDomUntil = Date.now() + 3000;
        var q = findQuill('寫入', 'insertText');
        if (!q) return;
        var importedText = {payload};
        var insertIndex = Math.max(0, q.getLength() - 1);
        var existingText = q.getText(0, insertIndex);
        var separator = existingText.trim() ? '\n\n' : '';
        var textToInsert = separator + importedText;
        q.insertText(insertIndex, textToInsert, 'user');

        // Match the doc's own convention: the collab tool's 「自動標題」 turns any line
        // holding a timecode or a `===` divider into an h1, and its sidebar outline
        // lists *only* h1-h3. Inserting as plain text would leave our entries missing
        // from that outline, so colleagues could not navigate to them. Same pattern
        // and same formatLine call the page itself uses.
        var timecodePattern = /\d{{1,3}}\s*[:：]\s*[0-5]\d\s*[:：]\s*[0-5]\d/;
        var separatorPattern = /(?:[=＝]\s*){{3,}}/;
        var headingCount = 0;
        try {{
          var lines = q.getLines(insertIndex + separator.length, importedText.length);
          lines.forEach(function (line) {{
            var lineStart = q.getIndex(line);
            var lineText = q.getText(lineStart, line.length()).replace(/\n$/, '');
            if (!timecodePattern.test(lineText) && !separatorPattern.test(lineText)) return;
            q.formatLine(lineStart, Math.max(1, lineText.length), 'header', 1, 'user');
            headingCount += 1;
          }});
        }} catch (fmtErr) {{
          console.error('[news-script-tool] heading formatting failed', fmtErr);
        }}

        // 寫完立刻把內容推上伺服器（為什麼需要，見 COLLAB_EDIT_PRELUDE 的 nudgePush）。
        nudgePush();
        var lineCount = importedText.split('\n').length;
        send({{ Ok: '已寫入 ' + lineCount + ' 行到文件最下方（其中 ' + headingCount + ' 行設為標題）。' }});
      }} catch (e) {{
        send({{ Err: String(e) }});
      }}
    }})();
    "#,
        prelude = COLLAB_EDIT_PRELUDE
    )
}

/// 寫入前的最後確認結果，回給畫面與紀錄。
#[derive(Serialize)]
struct CheckedAppendDto {
    /// 協作工具回報的訊息；整批都已經在文件裡時是 None（沒有寫入動作）。
    message: Option<String>,
    /// 這次被濾掉的 slug 或分隔線 —— 多半是另一台電腦剛寫進去的。
    dropped: Vec<String>,
}

/// 「重新讀文件 → 濾掉已經在裡面的 → 寫入」，整段佔住同一次協作排隊權。
///
/// 解決的是兩台電腦同時開自動寫入的重複寫入：比對跟寫入之間隔著產生關鍵字的那幾十
/// 秒，對方在這段期間寫進去的東西這邊看不到。把確認挪到動手前一刻，危險窗就從幾十秒
/// 縮到「重新讀完到寫下去」之間。
///
/// 這是降低機率不是保證：Yjs 同步還有零點幾秒的延遲，兩台在那個瞬間交錯仍會重複。
/// 真正的保證只有「同一時間只開一台自動寫入」。
#[tauri::command]
async fn append_to_collab_doc_checked(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    parts: Vec<news_script_core::doc_match::WritePart>,
    header: Option<String>,
    log_note: Option<String>,
    prelist: Option<Vec<String>>,
) -> Result<CheckedAppendDto, String> {
    require_main_window(&window)?;
    if parts.iter().all(|p| p.text.trim().is_empty()) {
        return Err("沒有可寫入的內容。".to_string());
    }
    let cfg = lock_or_recover(&state.config).clone();
    let (today, previous) = inews::broadcast_days(inews::taipei_now(), &cfg.inews.broadcast_day_start);

    let _turn = collab_turn(&state).await?;
    let doc_text = eval_in_collab_locked(&app, &state, SCRAPE_SCRIPT).await?;
    // 協作文件剛大量變動：這次不寫，回 [未就緒]，前端把稿留著、下一輪再試（v0.3.29）。
    if let Some(left) = bulk_check(&state, &doc_text, &today, &cfg) {
        return Err(format!("[未就緒] 協作文件剛有大量變動（有人整段貼上或刪除），等 {left} 秒文件穩定再寫入。"));
    }
    let prelist = prelist.unwrap_or_default();
    let filtered = news_script_core::doc_match::filter_write_parts_with_prelist(
        &parts,
        header.as_deref(),
        &prelist,
        &doc_text,
        &today,
        &previous,
        &cfg.markers.refresh_keywords,
    );

    let log = |line: String| {
        if let Some(dir) = inews_log_dir() {
            inews::append_log(&dir, &line);
        }
    };
    if !filtered.dropped.is_empty() {
        log(format!("[寫入] 寫入前重新比對，濾掉已在文件裡的：{}", filtered.dropped.join("、")));
    }
    if filtered.text.trim().is_empty() {
        if let Some(note) = &log_note {
            log(format!("[寫入] 整批都已經在文件裡，沒有寫入：{note}"));
        }
        return Ok(CheckedAppendDto { message: None, dropped: filtered.dropped });
    }

    let r = eval_in_collab_locked(&app, &state, &build_append_script(&filtered.text)).await;
    let timed_out = matches!(&r, Err(e) if e == COLLAB_EVAL_TIMEOUT);
    if r.is_ok() || timed_out {
        // 自己寫進去的行數（加上前面那一行空行），下一次讀文件時不算成「大量變動」。
        // 逾時時多半也已經寫進去了（#10），一樣算，免得下一輪被自己的寫入擋成 [未就緒]。
        lock_or_recover(&state.bulk).own += filtered.text.lines().count() + 1;
    }
    if let Some(note) = &log_note {
        match &r {
            Ok(_) => log(format!("[寫入] 成功：{note}")),
            Err(_) if timed_out => log(format!(
                "[寫入] 未確認：{note}｜10 秒內沒收到回覆，稿子可能已經寫進文件；自動刷新不停，下一輪重新比對確認"
            )),
            Err(e) => log(format!("[寫入] 失敗：{note}｜{e}")),
        }
    }
    let message = r.map_err(|e| append_error_for_frontend(&e))?;
    Ok(CheckedAppendDto { message: Some(message), dropped: filtered.dropped })
}

/// 把協作文件裡幾行的時間換掉（v0.3.9）。每一行先重新定位：第 `line` 行的內容必須
/// 跟讀文件時完全相同、舊時間還在原位，才只把那幾個字換掉（保留行內格式和該行的
/// 標題格式），source 用 `"user"` 讓 Yjs 同步給其他人。對不上就放棄那一行。
fn build_correct_script(fixes: &[news_script_core::doc_match::TimeCorrection]) -> String {
    let payload = serde_json::to_string(fixes).unwrap_or_else(|_| "[]".into());
    format!(
        r#"
    (function() {{
{prelude}
      try {{
        window.__collabGuardIgnoreDomUntil = Date.now() + 3000;
        var q = findQuill('校正時間', 'updateContents');
        if (!q) return;
        var Delta = Quill.import('delta');
        var fixes = {payload};
        var results = fixes.map(function (f) {{
          try {{
            var line = q.getLines()[f.line];
            if (!line) return {{ ok: false, reason: '文件沒有第 ' + (f.line + 1) + ' 行了' }};
            var start = q.getIndex(line);
            var text = q.getText(start, Math.max(0, line.length() - 1));
            if (text !== f.line_text) return {{ ok: false, reason: '該行內容已變動：' + text }};
            if (text.substr(f.offset, f.old_time.length) !== f.old_time) return {{ ok: false, reason: '舊時間不在原位' }};
            var at = start + f.offset;
            var ops = q.getContents(at, f.old_time.length).ops;
            var attrs = (ops[0] && ops[0].attributes) || {{}};
            q.updateContents(new Delta().retain(at).delete(f.old_time.length).insert(f.new_time, attrs), 'user');
            var expected = text.slice(0, f.offset) + f.new_time + text.slice(f.offset + f.old_time.length);
            if (q.getText(start, expected.length) !== expected) return {{ ok: false, reason: '改完後內容跟預期不同' }};
            return {{ ok: true }};
          }} catch (e) {{
            return {{ ok: false, reason: String(e) }};
          }}
        }});
        // 跟寫入同一個理由：讓校正好的時間立刻推上伺服器。
        nudgePush();
        send({{ Ok: JSON.stringify(results) }});
      }} catch (e) {{
        send({{ Err: String(e) }});
      }}
    }})();
    "#,
        prelude = COLLAB_EDIT_PRELUDE
    )
}

#[derive(Deserialize)]
struct CorrectReply {
    ok: bool,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize, Default)]
struct CorrectDto {
    /// `slug 舊 → 新`，這一輪改好的。
    corrected: Vec<String>,
    /// 要改但改的時候內容不符，下一輪重判。
    failed: Vec<String>,
    /// 新時間還沒連續出現夠多輪，先等。
    waiting: usize,
    /// 協作文件剛大量變動，這一輪不校正，還要等幾秒（v0.3.29）。
    held_seconds: u64,
}

/// 時間校正（v0.3.9）：rundown 已播出的列（`InewsMeta::time_rows`）對今天段落，時間
/// 不同、而且同一個新時間連續 `correct_time_stable_rounds` 輪都一樣的行就改掉。
#[tauri::command]
async fn correct_collab_times(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    rows: Vec<news_script_core::doc_match::TimeRow>,
) -> Result<CorrectDto, String> {
    use news_script_core::doc_match::{plan_time_corrections, stable_corrections, streak_key};
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    if !cfg.inews.correct_time {
        return Ok(CorrectDto::default());
    }
    let (today, _) = inews::broadcast_days(inews::taipei_now(), &cfg.inews.broadcast_day_start);
    let plan = if rows.is_empty() {
        Default::default()
    } else {
        let doc = scrape_collab_text(&app, &state).await?;
        if let Some(left) = bulk_check(&state, &doc, &today, &cfg) {
            return Ok(CorrectDto { held_seconds: left, ..Default::default() });
        }
        plan_time_corrections(&doc, &today, &rows, &cfg.markers.refresh_keywords, cfg.inews.correct_time_max_delta_minutes)
    };
    let log_dir = inews_log_dir();
    let log = |line: String| {
        if let Some(dir) = &log_dir {
            inews::append_log(dir, &line);
        }
    };

    let (ready, waiting) = {
        let mut fix = lock_or_recover(&state.time_fix);
        if fix.day != today {
            fix.day = today.clone();
            fix.logged.clear();
        }
        let r = stable_corrections(&mut fix.seen, &plan.corrections, cfg.inews.correct_time_stable_rounds);
        for s in &plan.skips {
            if fix.logged.insert(s.clone()) {
                log(format!("[校正略過] {s}"));
            }
        }
        r
    };

    let mut dto = CorrectDto { waiting, ..Default::default() };
    if ready.is_empty() {
        return Ok(dto);
    }
    let reply = eval_in_collab_and_wait(&app, &state, &build_correct_script(&ready)).await?;
    let results: Vec<CorrectReply> = serde_json::from_str(&reply).map_err(|e| format!("校正結果無法解讀：{e}"))?;
    let mut fix = lock_or_recover(&state.time_fix);
    for (c, r) in ready.iter().zip(results) {
        let what = format!("{} {} → {}", c.slug, c.old_time, c.new_time);
        if r.ok {
            log(format!("[校正] {what}"));
            fix.seen.remove(&streak_key(c));
            dto.corrected.push(what);
        } else {
            let reason = r.reason.unwrap_or_default();
            log(format!("[校正略過] {}：內容不符，下一輪重新判斷（{what}；{reason}）", c.slug));
            dto.failed.push(format!("{what}（{reason}）"));
        }
    }
    Ok(dto)
}

#[derive(Deserialize)]
struct CompareEntry {
    slug: String,
    #[serde(default)]
    time: String,
    /// 跨天比對用：前一天段落裡同一個 slug，標題也相同才算重播。
    #[serde(default)]
    title: String,
    /// 這張卡片算在哪一節（`1800`）：沒有累積時間時判斷 (抓18) 用（v0.3.20）。
    #[serde(default)]
    show: String,
}

#[tauri::command]
async fn compare_with_collab_doc(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    entries: Vec<CompareEntry>,
) -> Result<CompareDto, String> {
    use news_script_core::doc_match::{day_sections, match_in_days, normalize_title, previous_day_lines, EntryQuery, MatchStatus};
    require_main_window(&window)?;
    let doc_text = scrape_collab_text(&app, &state).await?;

    let cfg = lock_or_recover(&state.config).clone();
    let (today, previous) = inews::broadcast_days(inews::taipei_now(), &cfg.inews.broadcast_day_start);
    let bulk_hold_seconds = bulk_check(&state, &doc_text, &today, &cfg).unwrap_or(0);
    let days = day_sections(&doc_text, &today, &previous);
    // 工具自己加在標題前面的前綴和 slug 標記，跨天比對標題時不算。
    let a = &cfg.annotations;
    let strip: Vec<String> = [&a.latest_prefix, &a.exclusive_prefix, &a.no_upload_label, &a.copyright_label, &a.allowed_upload_label]
        .into_iter()
        .cloned()
        .collect();
    let title_strip = cfg.inews.cross_day_title_match.then_some(strip.as_slice());

    let hold_auto_write = days.has_dividers && title_strip.is_some() && days.previous.is_none();
    let warning = if !days.has_dividers {
        Some("協作文件裡找不到任何日期分隔線（==========MMDD==========），改成比對整份文件：跨天重複使用的 slug 可能被誤判為已上傳。".to_string())
    } else if hold_auto_write {
        Some(format!("協作文件裡找不到前一天 {previous} 的日期分隔線：前一天已上傳的重播會被當成新稿，這一輪不自動寫入，請確認後手動寫入。"))
    } else {
        None
    };
    let header_to_add = match (&days.today, cfg.inews.auto_date_header) {
        (None, true) => days.today_header.clone(),
        _ => None,
    };

    // Results come back in the order sent: the UI pairs them by position, since two
    // versions of one slug (different 累積時間) can get different answers.
    let ranges = {
        let r = lock_or_recover(&state.show_ranges);
        if r.0 == today { r.1.clone() } else { Default::default() }
    };
    let mut counts = [0usize; 5]; // 待處理、已在文件、要重貼、已剔除、其中跨天
    let mut suspects = Vec::new();
    let results: Vec<MatchResultDto> = entries
        .iter()
        .map(|e| {
            let q = EntryQuery {
                slug: &e.slug,
                time: &e.time,
                title: &e.title,
                show: &e.show,
                range: ranges.get(&e.show),
                divider_position: cfg.inews.divider_position,
            };
            let r = match_in_days(q, &days, &doc_text, &cfg.markers.refresh_keywords, title_strip);
            counts[match r.status {
                MatchStatus::ToCut => 0,
                MatchStatus::InDoc => 1,
                MatchStatus::KeepRefresh | MatchStatus::PreListed => 2,
                MatchStatus::Removed => 3,
            }] += 1;
            counts[4] += r.cross_day as usize;
            // 前一天有同 slug 卻當新稿：把兩邊的標題寫出來，查跨天比對為什麼沒對上。
            if r.status == MatchStatus::ToCut {
                let prev = previous_day_lines(&e.slug, &days, &strip);
                if !prev.is_empty() {
                    let theirs: Vec<String> = prev.iter().map(|(line, t)| format!("「{line}」→{t}")).collect();
                    suspects.push(format!(
                        "{}｜這則標題「{}」→{}｜前一天 {}",
                        e.slug,
                        e.title,
                        normalize_title(&e.title, &strip),
                        theirs.join("、")
                    ));
                }
            }
            MatchResultDto {
                slug: e.slug.clone(),
                status: match r.status {
                    MatchStatus::ToCut => "to_cut",
                    MatchStatus::InDoc => "in_doc",
                    MatchStatus::KeepRefresh | MatchStatus::PreListed => "keep_refresh",
                    MatchStatus::Removed => "removed",
                }
                .to_string(),
                prelisted: r.status == MatchStatus::PreListed,
                matched_line: r.matched_line,
                cross_day: r.cross_day,
                same_show_in_doc: r.same_show_in_doc,
            }
        })
        .collect();

    let found = |s: &Option<String>| s.as_ref().map_or("找不到".to_string(), |t| format!("{} 行", t.lines().count()));
    let mut log = vec![format!(
        "[比對] 播出日 {today}：{}・前一天 {previous}：{}・跨天標題比對{}・文件 {} 行｜{} 則：待處理 {}、已在文件 {}、要重貼 {}、已剔除 {}（其中跨天 {}）",
        found(&days.today),
        found(&days.previous),
        if title_strip.is_some() { "開" } else { "關" },
        doc_text.lines().count(),
        entries.len(),
        counts[0],
        counts[1],
        counts[2],
        counts[3],
        counts[4],
    )];
    if let Some(w) = &warning {
        log.push(format!("[比對] 警告：{w}"));
    }
    log.extend(suspects.iter().map(|s| format!("[比對] 前一天有同 slug，當新稿寫：{s}")));
    let log = log.join("\n");
    let mut last = lock_or_recover(&state.last_compare_log);
    if *last != log {
        if let Some(dir) = inews_log_dir() {
            for line in log.lines() {
                inews::append_log(&dir, line);
            }
        }
        *last = log;
    }
    drop(last);

    Ok(CompareDto {
        results,
        day: CompareDayDto {
            today: today.clone(),
            today_found: days.today.is_some(),
            header_to_add,
            warning,
            hold_auto_write,
            prelist_wanted: !cfg.inews.prelist_queue.trim().is_empty()
                && news_script_core::doc_match::prelist_wanted(&doc_text, &today, &previous),
            bulk_hold_seconds,
        },
    })
}

// --- 晚報 (evening bulletin) list ---

#[derive(Serialize)]
struct EveningMatchDto {
    slug: String,
    status: String, // "hit" | "no_online" | "not_found"
    matched_line: Option<String>,
}

/// Matches evening-rundown slugs against one day's block of the shared doc. Read-only:
/// the evening list is never written anywhere, it is only copied or saved as txt.
#[tauri::command]
async fn compare_evening(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    slugs: Vec<String>,
    mmdd: String,
) -> Result<Vec<EveningMatchDto>, String> {
    use news_script_core::doc_match::{date_section, match_evening, EveningStatus};
    require_main_window(&window)?;
    let doc_text = scrape_collab_text(&app, &state).await?;
    let section = date_section(&doc_text, &mmdd)
        .ok_or_else(|| format!("協作文件裡找不到 {mmdd} 的日期分隔線（========{mmdd}========），請確認日期。"))?;
    let markers = lock_or_recover(&state.config).evening.no_online_markers.clone();
    Ok(slugs
        .into_iter()
        .map(|slug| {
            let r = match_evening(&slug, &section, &markers);
            EveningMatchDto {
                slug,
                status: match r.status {
                    EveningStatus::Hit => "hit",
                    EveningStatus::NoOnline => "no_online",
                    EveningStatus::NotFound => "not_found",
                }
                .to_string(),
                matched_line: r.matched_line,
            }
        })
        .collect())
}

/// The evening cards and edits, kept beside config.toml so they survive a restart.
/// Stored as the front end's own JSON: only the front end reads it, and keeping it
/// opaque here means a new card field never needs a matching Rust change.
fn evening_state_path() -> Option<std::path::PathBuf> {
    config_path().map(|p| p.with_file_name("evening.json"))
}

#[tauri::command]
fn load_evening_state(window: tauri::Window) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    match evening_state_path() {
        Some(p) if p.exists() => std::fs::read_to_string(p).map(Some).map_err(|e| e.to_string()),
        _ => Ok(None),
    }
}

#[tauri::command]
fn save_evening_state(window: tauri::Window, json: String) -> Result<(), String> {
    require_main_window(&window)?;
    let path = evening_state_path().ok_or_else(|| "找不到設定檔存放路徑".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Write-then-rename so a crash mid-write can't leave a truncated file behind.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                if let Some(screen) = screen_of!(w) {
                    apply_window_size!(w, initial_window_size(load_window_size(), screen));
                }
            }
            cut::start_alive_beat(app.handle().clone());
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("cutvideo", cut::video_protocol)
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Resized(size) => {
                    let skip = window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false);
                    if !skip && size.width > 0 && size.height > 0 {
                        *lock_or_recover(&WINDOW_PENDING) = Some((size.width, size.height));
                    }
                }
                tauri::WindowEvent::CloseRequested { .. } => {
                    if let Some(s) = *lock_or_recover(&WINDOW_PENDING) {
                        if let Err(e) = save_window_size(s) {
                            log_window_error("記住視窗大小", e);
                        }
                    }
                }
                _ => {}
            }
        })
        .manage(AppState {
            config: Mutex::new(load_config_from_disk_or_default()),
            scrape_reply: Mutex::new(None),
            collab_turn: tokio::sync::Mutex::new(()),
            inews: Default::default(),
            last_compare_log: Mutex::new(String::new()),
            time_fix: Default::default(),
            bulk: Default::default(),
            show_ranges: Default::default(),
            collab_page: Default::default(),
        })
        .invoke_handler(tauri::generate_handler![
            import_folder,
            pick_folder,
            clear_folder,
            save_text_file,
            get_config,
            save_config,
            reset_config,
            get_api_key_status,
            set_api_key,
            clear_api_key,
            generate_keywords,
            generate_keywords_batch,
            normalize_text,
            open_collab_window,
            collab_health,
            collab_reset_cache,
            receive_scraped_text,
            compare_with_collab_doc,
            diagnose_collab_bridge,
            export_collab_text,
            append_to_collab_doc_checked,
            compare_evening,
            generate_group_keywords,
            load_evening_state,
            save_evening_state,
            import_inews,
            test_inews_connection,
            get_inews_credential_status,
            set_inews_credentials,
            clear_inews_credentials,
            open_inews_log_folder,
            correct_collab_times,
            append_decision_log,
            collab_idle_seconds,
            search_rundown_slugs,
            load_rundown_story,
            fetch_prelist,
            get_autostart,
            set_autostart,
            load_evening_from_records,
            load_write_session,
            save_write_session,
            set_window_size,
            cut::cut_load_day,
            cut::cut_save_review,
            cut::cut_reveal,
            cut::cut_request,
            cut::cut_preview,
            cut::cut_thumbs,
            cut::cut_watch_status,
            cut::cut_watch_start,
            cut::cut_watch_stop,
            cut::cut_check,
            cut::cut_evening,
            cut::cut_marks,
            cutter::cut_runtime_status,
            cutter::cut_runtime_install,
            cut::cut_notify
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod lock_tests {
    use super::lock_or_recover;
    use std::sync::{Arc, Mutex};

    /// 回歸：毒化之後還是要能拿到鎖。
    ///
    /// 舊寫法 `lock().unwrap()` 在這裡會 panic，而且是每一次都 panic —— 設定、匯入、
    /// 產生關鍵字全部跟著死，App 等於變磚只能重開。
    #[test]
    fn a_poisoned_lock_still_hands_back_its_value() {
        let m = Arc::new(Mutex::new(String::from("設定還在")));

        // 製造毒化：另一條執行緒持鎖時 panic。
        let m2 = Arc::clone(&m);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let _ = std::thread::spawn(move || {
            let _guard = m2.lock().unwrap();
            panic!("模擬持鎖時出事");
        })
        .join();
        std::panic::set_hook(previous);

        assert!(m.lock().is_err(), "這把鎖現在應該是毒化狀態");
        assert_eq!(*lock_or_recover(&m), "設定還在");
        // 毒化不會自己消失，所以第二次也要能拿到。
        assert_eq!(*lock_or_recover(&m), "設定還在");
    }
}

/// 寫入、時間校正注入腳本的 golden test（AUDIT_REPORT #1、#10）。
///
/// 腳本要在協作頁面裡跑才看得出對錯，所以這裡只負責「固定的輸入 → 產生腳本＋預期結果」，
/// 寫到 `app/tests/generated/collab-cases.js`；`app/tests/fake-quill.html` 用假的 Quill
/// 跑每一個腳本，比對文件文字、標題行、回覆。完全不碰真的協作文件。
/// `check.ps1` 先跑 cargo test（產生檔案）再開那一頁。
#[cfg(test)]
mod collab_script_cases {
    use super::{build_append_script, build_correct_script};
    use news_script_core::doc_match::{plan_time_corrections, TimeRow};
    use serde_json::{json, Value};

    const DOC: &str = "==========1119==========\n合成昨天0800 SOT 08:05:52\n==========1120==========\n合成掃街0800 SOT 08:05:52 社會\n合成掃街標題\n內文";

    fn row(slug: &str, time: &str) -> TimeRow {
        TimeRow {
            show: "0800".into(),
            slug: slug.into(),
            time: time.into(),
            nominal: 8 * 3600,
            start: 7 * 3600 + 30 * 60,
            end: 8 * 3600 + 55 * 60,
        }
    }

    fn cases() -> Vec<Value> {
        let write = "==== 08 ====\n\n合成颱風0900 SOT 09:01:00 生活\n合成颱風標題\n合成內文\n#颱風";
        let special = "合成引號0900 SOT 09:02:00\n\"雙引號\" '單引號' `反引號` ${x} \\反斜線 </script> \u{2028}行分隔";
        let plan = plan_time_corrections(DOC, "1120", &[row("合成掃街0800", "08:01:51")], &["抓新".to_string()], 10);
        assert_eq!(plan.corrections.len(), 1, "樣本文件要剛好有一行要校正");
        let fixed_doc = DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:01:51 社會");
        vec![
            json!({
                "name": "append：文件最下方空一行接上，時間行和分隔線設成標題",
                "doc": DOC,
                "script": build_append_script(write),
                "expectDoc": format!("{DOC}\n\n{write}"),
                "expectHeaders": ["==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：空文件不加前導空行",
                "doc": "",
                "script": build_append_script("合成第一則0600 SOT 06:01:00"),
                "expectDoc": "合成第一則0600 SOT 06:01:00",
                "expectHeaders": ["合成第一則0600 SOT 06:01:00"],
                "expectReply": { "Ok": "已寫入 1 行到文件最下方（其中 1 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：引號、反斜線、</script>、行分隔字元原樣寫入",
                "doc": DOC,
                "script": build_append_script(special),
                "expectDoc": format!("{DOC}\n\n{special}"),
                "expectHeaders": ["合成引號0900 SOT 09:02:00"],
                "expectReply": { "Ok": "已寫入 2 行到文件最下方（其中 1 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                // #10：腳本是同步寫完才回覆的。回覆送不回來（App 端 10 秒逾時）時文件其實已經寫進去，
                // 所以「逾時」不能當成「沒寫」——後端改回 [未就緒]（append_error_for_frontend），
                // 前端把稿留著、不停自動刷新，下一輪重新比對文件確認。
                "name": "append：回覆一直沒送回（逾時）時，文件已經寫進去了",
                "doc": DOC,
                "script": build_append_script(write),
                "replyHangs": true,
                "expectDoc": format!("{DOC}\n\n{write}"),
                "expectHeaders": ["==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：頁面沒有 Quill 時回錯誤、不動文件",
                "doc": DOC,
                "script": build_append_script(write),
                "noQuill": true,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "協作工具頁面上找不到 Quill，無法寫入。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "correct：只換時間字串，行的標題格式保留",
                "doc": DOC,
                "headers": ["合成掃街0800 SOT 08:05:52 社會"],
                "script": build_correct_script(&plan.corrections),
                "expectDoc": fixed_doc,
                "expectHeaders": ["合成掃街0800 SOT 08:01:51 社會"],
                "expectReply": { "Ok": "[{\"ok\":true}]" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "correct：讀文件之後那一行被改過，就放棄、不動文件",
                "doc": DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:05:52 社會(勿上網)"),
                "script": build_correct_script(&plan.corrections),
                "expectDoc": DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:05:52 社會(勿上網)"),
                "expectHeaders": [],
                "expectReply": { "Ok": "[{\"ok\":false,\"reason\":\"該行內容已變動：合成掃街0800 SOT 08:05:52 社會(勿上網)\"}]" },
                "expectPagehide": 1,
            }),
        ]
    }

    #[test]
    fn collab_script_cases_are_written_for_the_fake_quill_page() {
        let cases = cases();
        let body = format!(
            "// 自動產生：cargo test（main.rs collab_script_cases）。不要手改、不要 commit。\nwindow.__collabCases = {};\n",
            serde_json::to_string_pretty(&cases).unwrap()
        );
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("tests").join("generated");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collab-cases.js");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
            std::fs::write(&path, body).unwrap();
        }
    }
}

#[cfg(test)]
mod window_size_tests {
    use super::{auto_window_size, initial_window_size, parse_window_preset};

    #[test]
    fn the_default_window_is_one_preset_smaller_than_the_screen() {
        assert_eq!(auto_window_size((1920, 1080)), Some((1280, 720)));
        assert_eq!(auto_window_size((2560, 1440)), Some((1920, 1080)));
        assert_eq!(auto_window_size((3840, 2160)), Some((2560, 1440)));
        // 1920×1200 之類的螢幕：寬高都要放得下。
        assert_eq!(auto_window_size((1920, 1200)), Some((1280, 720)));
        // 720 的螢幕沒有更小一級：最大化。
        assert_eq!(auto_window_size((1280, 720)), None);
    }

    #[test]
    fn a_remembered_size_wins_unless_it_no_longer_fits_the_screen() {
        assert_eq!(initial_window_size(Some((1500, 900)), (1920, 1080)), Some((1500, 900)));
        // 上次在 4K 螢幕拉大的，換到 1080 的螢幕就改回自動。
        assert_eq!(initial_window_size(Some((2560, 1440)), (1920, 1080)), Some((1280, 720)));
        assert_eq!(initial_window_size(None, (2560, 1440)), Some((1920, 1080)));
    }

    #[test]
    fn settings_presets_parse_and_reject_unknown_sizes() {
        assert_eq!(parse_window_preset("1920x1080", (3840, 2160)), Ok(Some((1920, 1080))));
        assert_eq!(parse_window_preset("auto", (1920, 1080)), Ok(Some((1280, 720))));
        assert!(parse_window_preset("1000x500", (1920, 1080)).is_err());
        assert!(parse_window_preset("big", (1920, 1080)).is_err());
    }

    #[test]
    fn percent_decode_handles_multibyte_utf8_after_percent_without_panic() {
        assert_eq!(super::percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        assert_eq!(super::percent_decode("bad%中文tail"), "bad%中文tail");
        assert_eq!(super::percent_decode("ok%20%"), "ok %");
    }

    #[test]
    fn broadcast_day_start_shift_handles_midnight_rollover() {
        let bds = super::parse_broadcast_day_start_secs("02:00");
        assert_eq!(bds, 7200);
        let shift = |s: i64| if s < bds { s + 86_400 } else { s };
        // 凌晨 00:30 (1800s) 視為前一天播出日延續 (88200s)，應大於 18:30 (66600s) 與 19:30 (70200s)。
        assert!(shift(18 * 3600 + 30 * 60) <= shift(30 * 60));
        assert!(shift(19 * 3600 + 30 * 60) <= shift(30 * 60));
    }
}
