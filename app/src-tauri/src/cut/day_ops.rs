//! 剪輯頁當日狀態讀取、人工確認、重剪需求與開資料夾。

use super::media::FRAME;
use super::{computer_name, cut_config, cut_root, inside_root, read_json, read_json_object, safe_file_stem, valid_day};
use crate::{require_main_window, AppState};
use std::path::{Path, PathBuf};

#[cfg(test)]
pub(super) fn load_day(root: &Path, day: &str) -> Result<serde_json::Value, String> {
    load_day_with_deliver(root, day, "")
}

pub(super) fn load_day_with_deliver(
    root: &Path,
    day: &str,
    cfg_deliver_root: &str,
) -> Result<serde_json::Value, String> {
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
            if let Ok(v) = read_json(&p) {
                if let Some(slug) = v.get("slug").and_then(|s| s.as_str()) {
                    reviews.insert(slug.to_string(), v.clone());
                }
            }
        }
    }
    let (pending, results) = load_requests(root, day);
    let delivered_dir = root.join("delivered");
    let delivered = read_json_object(&delivered_dir.join(format!("{day}.json")))
        .unwrap_or_else(|| serde_json::json!({}));
    let delivering = read_json_object(&delivered_dir.join("active.json"))
        .unwrap_or(serde_json::Value::Null);
    let deliver_enabled = !cfg_deliver_root.trim().is_empty()
        || read_json(&root.join("config.json"))
            .ok()
            .and_then(|v| v.get("deliver_root").and_then(|s| s.as_str()).map(|s| !s.trim().is_empty()))
            .unwrap_or(false);
    Ok(serde_json::json!({
        "root": root.display().to_string(), "state": state, "reviews": reviews,
        "pending": pending, "results": results,
        "delivered": delivered, "delivering": delivering, "deliver_enabled": deliver_enabled,
    }))
}

/// verdict 是空字串 = 撤回人工確認；deliver 是 Some("stop") = 停止搬移（保留 verdict，例如「重剪」不影響正確率）。
pub(super) fn save_review(
    root: &Path,
    day: &str,
    slug: &str,
    verdict: &str,
    deliver: Option<&str>,
    by: &str,
    at: &str,
) -> Result<(), String> {
    if !matches!(verdict, "對" | "重剪" | "") {
        return Err(format!("不認得的確認結果：{verdict}"));
    }
    if let Some(d) = deliver {
        if !matches!(d, "" | "stop") {
            return Err(format!("不認得的搬移控制：{d}"));
        }
    }
    if slug.trim().is_empty() {
        return Err("slug 是空的".into());
    }
    let dir = root.join("review").join(day);
    let path = dir.join(format!("{}.json", safe_file_stem(slug)));
    let stop_deliver = match deliver {
        Some("stop") => true,
        Some("") => false,
        Some(_) => unreachable!(),
        None if verdict == "重剪" => read_json_object(&path)
            .and_then(|v| v.get("deliver").and_then(|s| s.as_str()).map(|s| s == "stop"))
            .unwrap_or(false),
        None => false,
    };
    if verdict.is_empty() && !stop_deliver {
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
    let mut body = serde_json::json!({ "slug": slug, "verdict": verdict, "by": by, "at": at });
    if stop_deliver {
        if let Some(o) = body.as_object_mut() {
            o.insert("deliver".into(), serde_json::Value::String("stop".into()));
        }
    }
    let json = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    crate::atomic_write(&path, &json)?;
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

#[tauri::command]
pub fn cut_load_day(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let cfg = cut_config(&state);
    load_day_with_deliver(&cut_root(&state), valid_day(&day)?, &cfg.deliver_root)
}

#[tauri::command]
pub fn cut_save_review(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    slug: String,
    verdict: String,
    deliver: Option<String>,
) -> Result<(), String> {
    require_main_window(&window)?;
    let by = computer_name();
    let at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    save_review(
        &cut_root(&state),
        valid_day(&day)?,
        &slug,
        &verdict,
        deliver.as_deref(),
        &by,
        &at,
    )
}

/// 目標存在且在 root 內則直接選取；指向 root 外部則拒絕；未產出或已搬走時退回最近父資料夾或 root。
pub(super) fn resolve_reveal_target(root: &Path, path: &str) -> Result<PathBuf, String> {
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

/// `/select,` 必須留在引號外並只包路徑（`/select,"E:\...\a b.mp4"`），否則 explorer 遇空白／逗號不認得。
pub(super) fn explorer_reveal_arg(shown: &str, is_file: bool) -> String {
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
    // canonicalize 在 Windows 會加 \\?\ 前綴，explorer 不認得；沿用 cutter::plain_path 還原。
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

/// 讀取 `requests\YYYYMMDD\` 待處理清單與 `done\` 各 slug 最新結果，供重開 App 接續。
pub(super) fn load_requests(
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
                let old_at = old.get("request")?.get("at")?.as_str()?;
                let old_file = old.get("file").and_then(|f| f.as_str()).unwrap_or_default();
                let old_req_name = old_file
                    .strip_suffix(".result.json")
                    .map(|s| format!("{s}.json"))
                    .unwrap_or_default();
                let cur_req_name = format!("{stem}.json");
                Some(old_at < at.as_str() || (old_at == at.as_str() && old_req_name < cur_req_name))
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
pub(super) struct Sender {
    pub(super) by: String,
    pub(super) at: String,
    pub(super) stamp: String,
}

pub(super) fn write_request(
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
    let done_dir = dir.join("done");
    let stem = safe_file_stem(slug);
    let mut name = format!("{stem}__{}.json", who.stamp);
    if dir.join(&name).exists() || done_dir.join(&name).exists() {
        let mut found = None;
        for seq in 1..=999u32 {
            let cand = format!("{stem}__{}_{seq:03}.json", who.stamp);
            if !dir.join(&cand).exists() && !done_dir.join(&cand).exists() {
                found = Some(cand);
                break;
            }
        }
        name = found.ok_or_else(|| "同秒重剪需求過多，無法產生唯一檔名".to_string())?;
    }
    let path = dir.join(&name);
    let body = serde_json::json!({
        "slug": slug, "start": (start * 1e6).round() / 1e6, "frames": frames, "end": (end * 1e3).round() / 1e3,
        "by": who.by, "at": who.at, "note": "",
    });
    let json = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    crate::atomic_write(&path, &json)?;
    wake_deliver(root);
    Ok(name)
}

fn parse_req_local_time(raw: &str) -> Option<chrono::NaiveDateTime> {
    let trimmed = raw.trim();
    chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S"))
        .ok()
}

/// 取消指定 `day + slug` 尚未開始渲染的待處理需求（移入 `done/` 並刪 `.wait.json`），
/// 僅在該則尚未 `已剪輯` 且 review 為送單自動寫入的暫時 `重剪`（無 `deliver: "stop"`）時一併清理。
pub(super) fn cancel_requests(
    root: &Path,
    day: &str,
    slug: &str,
    by: &str,
    at: &str,
) -> Result<usize, String> {
    cancel_requests_at(root, day, slug, by, at, super::now_secs())
}

pub(super) fn cancel_requests_at(
    root: &Path,
    day: &str,
    slug: &str,
    by: &str,
    at: &str,
    watch_now_secs: f64,
) -> Result<usize, String> {
    if slug.trim().is_empty() {
        return Err("slug 是空的".into());
    }
    let dir = root.join("requests").join(day);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(0);
    };
    let mut matches: Vec<(std::path::PathBuf, String, serde_json::Value)> = Vec::new();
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
        let Ok(v) = read_json(&p) else { continue };
        if v.get("slug").and_then(|s| s.as_str()) != Some(slug) {
            continue;
        }
        matches.push((p, name, v));
    }
    if matches.is_empty() {
        return Ok(0);
    }

    let watch_running = super::watch_video::watch_view_with(root, watch_now_secs, "", "")["running"]
        .as_bool()
        .unwrap_or(false);
    let cancel_now = parse_req_local_time(at).unwrap_or_else(|| chrono::Local::now().naive_local());
    for (p, name, v) in &matches {
        let stem = name.strip_suffix(".json").unwrap_or(name);
        let has_wait = p.with_file_name(format!("{stem}.wait.json")).exists();
        let is_stale = v
            .get("at")
            .and_then(|s| s.as_str())
            .and_then(parse_req_local_time)
            .map(|req_at| (cancel_now - req_at).num_seconds() > 120)
            .unwrap_or(false);
        if !has_wait && watch_running && !is_stale {
            return Err("這筆重剪已經開始轉檔出片，無法取消".into());
        }
    }

    let done_dir = dir.join("done");
    let mut cancelled = 0usize;
    for (p, name, _v) in matches {
        std::fs::create_dir_all(&done_dir)
            .map_err(|e| format!("建立 {} 失敗：{e}", done_dir.display()))?;
        let dest = done_dir.join(&name);
        match std::fs::rename(&p, &dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("取消排隊失敗（{}）：{e}", p.display())),
        }
        let stem = name.strip_suffix(".json").unwrap_or(&name);
        let result_body = serde_json::json!({
            "ok": false,
            "cancelled": true,
            "error": "使用者已取消排隊",
            "by": by,
            "finished": at,
        });
        let result_json = serde_json::to_string_pretty(&result_body).map_err(|e| e.to_string())?;
        crate::atomic_write(&done_dir.join(format!("{stem}.result.json")), &result_json)?;
        let wait_path = p.with_file_name(format!("{stem}.wait.json"));
        if let Err(e) = std::fs::remove_file(&wait_path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("刪除 {} 失敗：{e}", wait_path.display()));
            }
        }
        cancelled += 1;
    }
    if cancelled > 0 {
        let is_done = read_json_object(&root.join("state").join(format!("{day}.json")))
            .and_then(|st| st.get(slug).cloned())
            .and_then(|rec| rec.get("status").and_then(|s| s.as_str()).map(|s| s == "已剪輯"))
            .unwrap_or(false);
        if !is_done {
            let rev_dir = root.join("review").join(day);
            if let Ok(rev_entries) = std::fs::read_dir(&rev_dir) {
                for entry in rev_entries.flatten() {
                    let rp = entry.path();
                    if rp.extension().and_then(|e| e.to_str()) != Some("json") {
                        continue;
                    }
                    let Some(rv) = read_json_object(&rp) else { continue };
                    if rv.get("slug").and_then(|s| s.as_str()) != Some(slug) {
                        continue;
                    }
                    let is_recut = rv.get("verdict").and_then(|s| s.as_str()) == Some("重剪");
                    let has_stop = rv.get("deliver").and_then(|s| s.as_str()) == Some("stop");
                    if is_recut && !has_stop {
                        if let Err(e) = std::fs::remove_file(&rp) {
                            if e.kind() != std::io::ErrorKind::NotFound {
                                return Err(format!("清理暫時重剪紀錄 {} 失敗：{e}", rp.display()));
                            }
                        }
                    }
                }
            }
        }
        wake_deliver(root);
    }
    Ok(cancelled)
}

#[tauri::command]
pub fn cut_request(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    day: String,
    slug: String,
    start: Option<f64>,
    frames: Option<u32>,
    cancel: Option<bool>,
) -> Result<String, String> {
    require_main_window(&window)?;
    let now = chrono::Local::now();
    let at = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let by = computer_name();
    let day = valid_day(&day)?;
    if cancel == Some(true) {
        let count = cancel_requests(&cut_root(&state), day, &slug, &by, &at)?;
        return Ok(format!("cancelled:{count}"));
    }
    let start = start.ok_or_else(|| "缺起點".to_string())?;
    let frames = frames.ok_or_else(|| "缺格數".to_string())?;
    let who = Sender {
        by,
        at,
        stamp: now.format("%Y%m%d-%H%M%S_%3f").to_string(),
    };
    write_request(&cut_root(&state), day, &slug, start, frames, &who)
}
