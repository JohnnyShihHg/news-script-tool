//! 呼叫 Python `news_cut` 進行預覽片段、鏡頭切點與波形、縮圖、健檢與晚報剪輯。

use super::{cut_config, cut_root, read_json, valid_day, valid_name};
use crate::{lock_or_recover, require_main_window, AppState};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager};

struct EveningCutJob {
    pid: u32,
    cancelled: Arc<AtomicBool>,
}

/// 追蹤進行中的晚報剪輯行程樹，供「緊急停止」與關閉主視窗時一併中止 Python／ffmpeg。
#[derive(Default)]
pub(crate) struct EveningCutState {
    active: Option<EveningCutJob>,
}

impl EveningCutState {
    pub(super) fn register(&mut self, pid: u32, cancelled: Arc<AtomicBool>) -> Result<(), String> {
        if self.active.is_some() {
            return Err("晚報剪輯已經在進行中".to_string());
        }
        self.active = Some(EveningCutJob { pid, cancelled });
        Ok(())
    }

    pub(super) fn take_for_cancel(&mut self) -> Option<u32> {
        let job = self.active.as_ref()?;
        job.cancelled.store(true, Ordering::SeqCst);
        Some(job.pid)
    }

    pub(super) fn clear_if_pid(&mut self, pid: u32) {
        if self.active.as_ref().is_some_and(|j| j.pid == pid) {
            self.active = None;
        }
    }
}

struct ClearEveningCutGuard {
    app: tauri::AppHandle,
    pid: u32,
}

impl Drop for ClearEveningCutGuard {
    fn drop(&mut self) {
        lock_or_recover(&self.app.state::<AppState>().evening_cut).clear_if_pid(self.pid);
    }
}

/// 清理晚報輸出資料夾中未完成轉檔留下的 `*.part.mp4`（不碰正式成品與封面／計畫檔）。
pub(crate) fn cleanup_part_mp4s(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_part = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.ends_with(".part.mp4"));
        if is_part && path.is_file() && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn kill_process_tree(pid: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        crate::cutter::no_window(&mut cmd);
        let out = cmd
            .output()
            .map_err(|e| format!("中止晚報剪輯行程失敗：{e}"))?;
        // 128 代表行程在 taskkill 前已自行結束
        if out.status.success() || out.status.code() == Some(128) {
            Ok(())
        } else {
            Err(format!(
                "中止晚報剪輯行程失敗（code {:?}）：{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Ok(())
    }
}

pub(crate) fn cancel_evening_cut_state(state: &AppState) -> Result<bool, String> {
    let pid = lock_or_recover(&state.evening_cut).take_for_cancel();
    let Some(pid) = pid else {
        return Ok(false);
    };
    kill_process_tree(pid)?;
    Ok(true)
}

/// ch04 一格（29.97），須與剪輯程式 `recording.FRAME` 一致。
pub(super) const FRAME: f64 = 1001.0 / 30000.0;

/// 預覽資料夾保留檔案上限，超過淘汰最舊的。
const KEEP_PREVIEWS: usize = 120;

/// 以日、範圍（毫秒）與張數決定預覽檔名，供已做過的片段直接重用。
pub(super) fn media_name(kind: &str, day: &str, from: f64, to: f64, count: u32) -> String {
    let ms = |t: f64| (t * 1000.0).round() as i64;
    format!("{kind}{day}_{}_{}_{count}", ms(from), ms(to))
}

/// 判斷預覽或縮圖結果是否因錄影未封檔而被尾端截斷（不得永久快取）。
pub(super) fn is_clamped_media(v: &serde_json::Value) -> bool {
    v.get("clamped_to").is_some_and(|x| !x.is_null())
}

/// 做過的結果（`memo`）和檔案都還在就直接重用，並更新時間避免被當成舊檔清除。
pub(super) fn reuse_media(memo: &Path, file: &Path) -> Option<serde_json::Value> {
    if !file.exists() {
        return None;
    }
    let v = read_json(memo).ok()?;
    if is_clamped_media(&v) {
        return None;
    }
    let now = std::time::SystemTime::now();
    for p in [memo, file] {
        let touched = std::fs::File::options().write(true).open(p).and_then(|f| f.set_modified(now));
        if let Err(e) = touched {
            if !p.is_dir() {
                eprintln!("[剪輯] 預覽檔更新時間失敗：{}：{e}", p.display());
            }
        }
    }
    Some(v)
}

fn remove_stale_file(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("[剪輯] 清理過期快取檔失敗：{}：{e}", path.display());
        }
    }
}

fn remember_media(memo: &Path, v: &serde_json::Value) {
    if let Err(e) = std::fs::write(memo, v.to_string()) {
        eprintln!("[剪輯] 預覽結果存不下來（下次會重做）：{}：{e}", memo.display());
    }
}

/// 僅在對應 `pv*.json` memo 存在且非截斷預覽時，才允許讀寫 `*.marks.json`。
pub(super) fn preview_memo_allows_marks_cache(pv_memo: &Path) -> bool {
    read_json(pv_memo)
        .ok()
        .is_some_and(|v| !is_clamped_media(&v))
}

pub(super) fn reuse_marks_cache(
    pv_memo: &Path,
    marks_memo: &Path,
    clip: &Path,
) -> Option<serde_json::Value> {
    if !preview_memo_allows_marks_cache(pv_memo) {
        return None;
    }
    reuse_media(marks_memo, clip)
}

pub(super) fn remember_marks_cache(
    pv_memo: &Path,
    marks_memo: &Path,
    v: &serde_json::Value,
) -> bool {
    if !preview_memo_allows_marks_cache(pv_memo) {
        remove_stale_file(marks_memo);
        return false;
    }
    remember_media(marks_memo, v);
    true
}

pub(super) fn preview_root(cfg: &news_script_core::config::CutConfig) -> PathBuf {
    let set = cfg.preview_dir.trim();
    if set.is_empty() {
        std::env::temp_dir().join("news-cut-preview")
    } else {
        PathBuf::from(set)
    }
}

pub(super) fn iso_day(day: &str) -> String {
    format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..])
}

/// 最新的 `keep` 個留著，其餘刪掉；刪不掉（正在播）下次再清。
pub(super) fn trim_previews(dir: &Path, keep: usize) {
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
pub(super) fn last_json_line(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
}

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

/// 剪輯環境健檢：`{ok, items: [{name, ok, need, detail}]}`。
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

/// 將舊版剪輯程式的 argparse 錯誤轉換為清空設定指引。
pub(super) fn old_cutter_hint(err: &str, dir: &str) -> String {
    if err.contains("invalid choice: 'check'") || err.contains("invalid choice: 'evening'") {
        format!("剪輯程式資料夾是舊版（{dir}）：請到設定 → 剪輯，把「剪輯程式資料夾」清空，改用 App 內附的剪輯程式")
    } else {
        err.to_string()
    }
}

pub(super) fn valid_iso_day(day: &str) -> Result<String, String> {
    let s = day.trim();
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map(|d| d.format("%Y-%m-%d").to_string())
        .map_err(|_| format!("日期格式不對：{day}"))
}

/// 晚報自動串剪與 Gemini 挑封面，進度透過 `evening-cut-progress` 事件傳回主視窗。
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
    if lock_or_recover(&state.evening_cut).active.is_some() {
        return Err("晚報剪輯已經在進行中".to_string());
    }
    let cfg = cut_config(&state);
    let mut cutter = crate::cutter::resolve(&app, &cfg)?;
    if let Some(key) = crate::resolve_api_key() {
        cutter.env.push(("NEWS_CUT_GEMINI_KEY", key));
    }
    let mmdd = format!("{}{}", &iso[5..7], &iso[8..10]);
    let out_dir = cut_root(&state).join(&mmdd).join("晚報");
    let dir = cutter.dir.display().to_string();
    let args = vec!["evening".to_string(), iso];
    let win = window.clone();
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut child = cutter
            .command(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("跑不動剪輯程式（{}）：{e}", cutter.python.display()))?;
        let pid = child.id();
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Err(e) = lock_or_recover(&app_handle.state::<AppState>().evening_cut)
            .register(pid, Arc::clone(&cancelled))
        {
            let _ = kill_process_tree(pid);
            let _ = child.wait();
            return Err(e);
        }
        let _guard = ClearEveningCutGuard {
            app: app_handle.clone(),
            pid,
        };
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
        if cancelled.load(Ordering::SeqCst) {
            let removed = cleanup_part_mp4s(&out_dir);
            if removed > 0 {
                crate::storage::log_decision(&format!(
                    "[晚報剪輯] 緊急停止後已清理 {removed} 個未完成暫存檔（{}）",
                    out_dir.display()
                ));
            }
            return Ok(serde_json::json!({
                "ok": false,
                "cancelled": true,
                "output_dir": out_dir.display().to_string(),
            }));
        }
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

/// 緊急停止進行中的晚報剪輯與其子行程（ffmpeg）。
#[tauri::command]
pub async fn cut_evening_cancel(
    window: tauri::Window,
    app: tauri::AppHandle,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let cancelled = tauri::async_runtime::spawn_blocking(move || {
        cancel_evening_cut_state(&app.state::<AppState>())
    })
    .await
    .map_err(|e| e.to_string())??;
    if cancelled {
        crate::storage::log_decision("[晚報剪輯] 緊急停止行程樹");
    }
    Ok(cancelled)
}

/// ch04 [from, to] 預覽片段，回傳 `{out, start, frames, frame}`。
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
        // 切點／波形另外由 cut_marks 做，讓預覽片段先回傳播放。
        "--no-marks".into(),
    ];
    let marks_memo = dir.join(format!("{name}.marks.json"));
    tauri::async_runtime::spawn_blocking(move || {
        trim_previews(&dir, KEEP_PREVIEWS);
        let v = run_news_cut(&cutter, &args)?;
        remove_stale_file(&marks_memo);
        if is_clamped_media(&v) {
            remove_stale_file(&memo);
        } else {
            remember_media(&memo, &v);
        }
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 預覽片段的鏡頭切點和聲音波形：`{cuts: [片段格號], wave: png 路徑}`；僅收預覽資料夾內的 mp4。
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
    let pv_memo = dir.join(format!("{name}.json"));
    let memo = dir.join(format!("{name}.marks.json"));
    if let Some(v) = reuse_marks_cache(&pv_memo, &memo, &clip) {
        return Ok(v);
    }
    let cutter = crate::cutter::resolve(window.app_handle(), &cfg)?;
    let args = vec!["marks".into(), "--clip".into(), clip.display().to_string()];
    tauri::async_runtime::spawn_blocking(move || {
        let v = run_news_cut(&cutter, &args)?;
        remember_marks_cache(&pv_memo, &memo, &v);
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// ch04 [from, to] 平均取 `count` 張縮圖，回傳 `{items: [{file, t, frame}], dir}`。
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
        if is_clamped_media(&v) {
            remove_stale_file(&memo);
        } else {
            remember_media(&memo, &v);
        }
        Ok(v)
    })
    .await
    .map_err(|e| e.to_string())?
}
