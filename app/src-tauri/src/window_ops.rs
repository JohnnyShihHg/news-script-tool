//! 主視窗尺寸記憶、關閉連動附屬視窗與開機自動啟動（HKCU Run）。

use crate::storage::{atomic_write, log_decision, state_file};
use crate::{cutter, lock_or_recover, require_main_window};
use std::sync::Mutex;
use tauri::Manager;

const WINDOW_PRESETS: [(u32, u32); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];

/// 寬高都比螢幕小的最大預設尺寸；720p 螢幕回傳 `None`（最大化）。
pub(crate) fn auto_window_size(screen: (u32, u32)) -> Option<(u32, u32)> {
    WINDOW_PRESETS
        .iter()
        .rev()
        .copied()
        .find(|&(w, h)| w < screen.0 && h < screen.1)
}

/// 記住的尺寸放得進目前螢幕就沿用，否則退回自動。
pub(crate) fn initial_window_size(
    remembered: Option<(u32, u32)>,
    screen: (u32, u32),
) -> Option<(u32, u32)> {
    match remembered {
        Some((w, h)) if w <= screen.0 && h <= screen.1 => Some((w, h)),
        _ => auto_window_size(screen),
    }
}

pub(crate) fn parse_window_preset(
    preset: &str,
    screen: (u32, u32),
) -> Result<Option<(u32, u32)>, String> {
    if preset == "auto" {
        return Ok(auto_window_size(screen));
    }
    let (w, h) = preset
        .split_once('x')
        .ok_or_else(|| format!("看不懂的視窗大小：{preset}"))?;
    let size = (
        w.parse::<u32>().map_err(|e| e.to_string())?,
        h.parse::<u32>().map_err(|e| e.to_string())?,
    );
    if !WINDOW_PRESETS.contains(&size) {
        return Err(format!("不支援的視窗大小：{preset}"));
    }
    Ok(Some(size))
}

fn load_window_size() -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(state_file("window.json")?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let size = (
        u32::try_from(v["width"].as_u64()?).ok()?,
        u32::try_from(v["height"].as_u64()?).ok()?,
    );
    (size.0 >= 640 && size.1 >= 400).then_some(size)
}

fn save_window_size(size: (u32, u32)) -> Result<(), String> {
    let path = state_file("window.json").ok_or_else(|| "找不到狀態存放路徑".to_string())?;
    atomic_write(
        &path,
        &serde_json::json!({ "width": size.0, "height": size.1 }).to_string(),
    )
}

fn log_window_error(what: &str, e: impl std::fmt::Display) {
    log_decision(&format!("[視窗] {what}失敗：{e}"));
}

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

pub(crate) fn apply_initial_window(app: &tauri::App) {
    if let Some(w) = app.get_webview_window("main") {
        if let Some(screen) = screen_of!(w) {
            apply_window_size!(w, initial_window_size(load_window_size(), screen));
        }
    }
}

/// 視窗關閉時要一併關閉的附屬視窗標籤：只有 `"main"` 關閉時才連帶關閉其餘視窗（如 `"collab"`）。
pub(crate) fn secondary_windows_to_close<'a>(
    closing_label: &str,
    open_labels: impl IntoIterator<Item = &'a str>,
) -> Vec<&'a str> {
    if closing_label != "main" {
        return Vec::new();
    }
    open_labels.into_iter().filter(|&l| l != "main").collect()
}

fn close_secondary_windows(closing_label: &str, app: &tauri::AppHandle) {
    let windows = app.webview_windows();
    let targets: Vec<String> =
        secondary_windows_to_close(closing_label, windows.keys().map(String::as_str))
            .into_iter()
            .map(str::to_string)
            .collect();
    for label in targets {
        if let Some(w) = windows.get(&label) {
            // 用 destroy() 繞過協作頁無條件 beforeunload 攔截，且在事件回呼內非同步派送不死鎖。
            if let Err(e) = w.destroy() {
                log_window_error(&format!("關閉附屬視窗 {label}"), e);
            }
        }
    }
}

pub(crate) fn on_main_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() != "main" {
        return;
    }
    match event {
        tauri::WindowEvent::Resized(size) => {
            let skip =
                window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false);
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
            let _ = crate::cut::media::cancel_evening_cut_state(
                &window.app_handle().state::<crate::AppState>(),
            );
            close_secondary_windows(window.label(), window.app_handle());
        }
        tauri::WindowEvent::Destroyed => {
            let _ = crate::cut::media::cancel_evening_cut_state(
                &window.app_handle().state::<crate::AppState>(),
            );
            close_secondary_windows(window.label(), window.app_handle());
        }
        _ => {}
    }
}

#[tauri::command]
pub fn set_window_size(window: tauri::Window, preset: String) -> Result<String, String> {
    require_main_window(&window)?;
    let screen = screen_of!(window).ok_or_else(|| "讀不到螢幕大小".to_string())?;
    let size = parse_window_preset(preset.trim(), screen)?;
    apply_window_size!(window, size);
    match size {
        Some(s) => {
            *lock_or_recover(&WINDOW_PENDING) = Some(s);
            save_window_size(s)?;
            Ok(format!(
                "視窗改成 {}×{}（螢幕 {}×{}），下次開 App 也是這個大小。",
                s.0, s.1, screen.0, screen.1
            ))
        }
        None => Ok(format!(
            "螢幕 {}×{} 沒有更小一級的尺寸，視窗改成最大化。",
            screen.0, screen.1
        )),
    }
}

#[cfg(windows)]
const AUTOSTART_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const AUTOSTART_NAME: &str = "NewsScriptTool";

#[cfg(windows)]
fn reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args(args);
    cutter::no_window(&mut cmd);
    cmd.output()
}

#[tauri::command]
pub fn get_autostart(window: tauri::Window) -> Result<bool, String> {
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
pub fn set_autostart(window: tauri::Window, enabled: bool) -> Result<(), String> {
    require_main_window(&window)?;
    #[cfg(windows)]
    {
        let out = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = format!("\"{}\"", exe.display());
            reg(&[
                "add",
                AUTOSTART_KEY,
                "/v",
                AUTOSTART_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &value,
                "/f",
            ])
        } else {
            reg(&["delete", AUTOSTART_KEY, "/v", AUTOSTART_NAME, "/f"])
        }
        .map_err(|e| e.to_string())?;
        // 本來就沒有的時候刪除會失敗，當成功（結果一樣）。
        if !out.status.success() && enabled {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        log_decision(if enabled {
            "[設定] 開機自動啟動：開"
        } else {
            "[設定] 開機自動啟動：關"
        });
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("只支援 Windows".to_string())
    }
}
