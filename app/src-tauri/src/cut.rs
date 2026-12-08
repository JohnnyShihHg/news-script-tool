//! 剪輯頁：讀自動剪輯程式（news-cut，另一個專案）的狀態檔、寫人工確認、播成品。
//!
//! 檔案介面（見 剪輯頁_規格.md §3）：
//! - `root\state\YYYYMMDD.json`：剪輯程式寫，這裡只讀。
//! - `root\review\YYYYMMDD\<slug>.json`：這裡寫 `{slug, verdict, by, at}`，剪輯程式讀來算正確率。
//! - 成品 mp4 用自訂協定 `cutvideo` 給 `<video>` 播，只放行 root 底下的 .mp4、只給主視窗。

use super::{lock_or_recover, require_main_window, AppState};
use std::path::{Path, PathBuf};
use tauri::Manager;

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
        .map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    let s = s.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

fn read_json(path: &Path) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{} 格式錯誤：{e}", path.display()))
}

fn load_day(root: &Path, day: &str) -> Result<serde_json::Value, String> {
    if !root.is_dir() {
        return Err(format!("找不到自動剪輯資料夾：{}", root.display()));
    }
    let state_path = root.join("state").join(format!("{day}.json"));
    let state = if state_path.exists() { read_json(&state_path)? } else { serde_json::Value::Null };
    let mut reviews = serde_json::Map::new();
    let dir = root.join("review").join(day);
    if dir.is_dir() {
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("讀不到 {}：{e}", dir.display()))? {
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
    Ok(serde_json::json!({ "root": root.display().to_string(), "state": state, "reviews": reviews }))
}

/// verdict 是空字串 = 撤回人工確認（刪掉那個檔）。
fn save_review(root: &Path, day: &str, slug: &str, verdict: &str, by: &str, at: &str) -> Result<(), String> {
    if !matches!(verdict, "對" | "重剪" | "") {
        return Err(format!("不認得的確認結果：{verdict}"));
    }
    if slug.trim().is_empty() {
        return Err("slug 是空的".into());
    }
    let dir = root.join("review").join(day);
    let path = dir.join(format!("{}.json", safe_file_stem(slug)));
    if verdict.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("刪不掉 {}：{e}", path.display())),
        };
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    let body = serde_json::json!({ "slug": slug, "verdict": verdict, "by": by, "at": at });
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?)
        .map_err(|e| format!("寫入 {} 失敗：{e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))
}

/// 路徑要真的存在、在 root 底下（解開 `..` 和捷徑之後），才放行。
fn inside_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(root).map_err(|e| format!("找不到自動剪輯資料夾 {}：{e}", root.display()))?;
    let p = std::fs::canonicalize(path).map_err(|e| format!("找不到 {}：{e}", path.display()))?;
    if p.starts_with(&root) {
        Ok(p)
    } else {
        Err(format!("不在自動剪輯資料夾裡：{}", path.display()))
    }
}

#[tauri::command]
pub fn cut_load_day(window: tauri::Window, state: tauri::State<'_, AppState>, day: String) -> Result<serde_json::Value, String> {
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
    save_review(&cut_root(&state), valid_day(&day)?, &slug, &verdict, &by, &at)
}

#[tauri::command]
pub fn cut_reveal(window: tauri::Window, state: tauri::State<'_, AppState>, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    let root = cut_root(&state);
    // 成品還沒出來時，開它應該在的資料夾。
    let target = if Path::new(&path).exists() { PathBuf::from(&path) } else { root.clone() };
    let p = inside_root(&root, &target)?;
    // canonicalize 在 Windows 會加 \\?\ 前綴，explorer 不認得。
    let shown = p.display().to_string().trim_start_matches(r"\\?\").to_string();
    let mut cmd = std::process::Command::new("explorer");
    if p.is_file() {
        cmd.arg(format!("/select,{shown}"));
    } else {
        cmd.arg(shown);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("開啟資料夾失敗：{e}"))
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
    let spec = header.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (len.saturating_sub(n), len.checked_sub(1)?)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() { len.checked_sub(1)? } else { b.parse::<u64>().ok()?.min(len.checked_sub(1)?) };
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

fn serve_video(root: &Path, uri_path: &str, range: Option<&str>) -> Resp {
    use std::io::{Read, Seek, SeekFrom};
    let Some(raw) = percent_decode(uri_path.trim_start_matches('/')) else {
        return plain(400, "路徑格式錯誤");
    };
    let path = PathBuf::from(&raw);
    let is_mp4 = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    if !is_mp4 {
        return plain(403, "只能播 mp4");
    }
    let path = match inside_root(root, &path) {
        Ok(p) => p,
        Err(e) => return plain(404, &e),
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
        None => (0, (CHUNK - 1).min(len - 1), true),
    };
    let mut buf = vec![0u8; if len == 0 { 0 } else { (end - start + 1) as usize }];
    if let Err(e) = f.seek(SeekFrom::Start(start)).and_then(|_| f.read_exact(&mut buf)) {
        return plain(500, &e.to_string());
    }
    let mut b = tauri::http::Response::builder()
        .header("Content-Type", "video/mp4")
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", buf.len().to_string());
    b = if partial {
        b.status(206).header("Content-Range", format!("bytes {start}-{end}/{len}"))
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
    let root = cut_root(&ctx.app_handle().state::<AppState>());
    let uri_path = req.uri().path().to_string();
    let range = req.headers().get("range").and_then(|v| v.to_str().ok()).map(str::to_string);
    tauri::async_runtime::spawn_blocking(move || responder.respond(serve_video(&root, &uri_path, range.as_deref())));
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
    fn day_must_be_eight_digits() {
        assert!(valid_day("20991231").is_ok());
        for bad in ["2099123", "..\\x1234", "2099-12-31", ""] {
            assert!(valid_day(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slug_becomes_a_safe_file_name() {
        assert_eq!(safe_file_stem("測試／新聞A"), "測試／新聞A");
        assert_eq!(safe_file_stem(r#"a/b\c:d*e?f"g<h>i|j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(safe_file_stem(" ..x.. "), "x");
        assert_eq!(safe_file_stem("..."), "_");
    }

    #[test]
    fn review_round_trips_and_can_be_withdrawn() {
        let root = temp_root("review");
        save_review(&root, "20991231", "假新聞A", "對", "PC1", "2099-12-31T07:00:00").unwrap();
        save_review(&root, "20991231", "假:新聞B", "重剪", "PC1", "2099-12-31T07:01:00").unwrap();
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
        std::fs::write(root.join("state").join("20991231.json"), "\u{feff}{\"假\":{\"slug\":\"假\"}}").unwrap();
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
        assert_eq!(percent_decode("E%3A%5C%E5%89%AA%5Ca.mp4").as_deref(), Some(r"E:\剪\a.mp4"));
        assert_eq!(percent_decode("%ZZ"), None);
        assert_eq!(percent_decode("%E5"), None);
    }

    #[test]
    fn video_only_served_from_inside_root_and_only_mp4() {
        let root = temp_root("video");
        let outside = temp_root("video-outside");
        std::fs::write(root.join("a.mp4"), b"0123456789").unwrap();
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        std::fs::write(outside.join("b.mp4"), b"x").unwrap();
        let enc = |p: &Path| p.display().to_string().replace('\\', "%5C").replace(':', "%3A");

        let r = serve_video(&root, &format!("/{}", enc(&root.join("a.mp4"))), Some("bytes=2-5"));
        assert_eq!(r.status(), 206);
        assert_eq!(r.body(), b"2345");
        assert_eq!(r.headers()["Content-Range"], "bytes 2-5/10");

        let r = serve_video(&root, &format!("/{}", enc(&root.join("a.mp4"))), None);
        assert_eq!(r.status(), 206);
        assert_eq!(r.body(), b"0123456789");

        assert_eq!(serve_video(&root, &format!("/{}", enc(&root.join("a.txt"))), None).status(), 403);
        assert_eq!(serve_video(&root, &format!("/{}", enc(&outside.join("b.mp4"))), None).status(), 404);
        let sneaky = root.join("..").join(outside.file_name().unwrap()).join("b.mp4");
        assert_eq!(serve_video(&root, &format!("/{}", enc(&sneaky)), None).status(), 404);
        assert_eq!(serve_video(&root, &format!("/{}", enc(&root.join("a.mp4"))), Some("bytes=50-")).status(), 416);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
