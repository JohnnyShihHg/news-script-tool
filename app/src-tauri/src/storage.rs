//! App 資料目錄、設定檔（TOML）、OS Keyring 帳密、原子寫檔與決策紀錄。

use crate::inews;
use crate::{lock_or_recover, require_main_window, AppState};
use news_script_core::config::Config;
use news_script_core::gemini;
use tauri_plugin_dialog::DialogExt;

pub(crate) const KEYRING_SERVICE: &str = "news-script-tool";
pub(crate) const KEYRING_USER: &str = "gemini_api_key";
pub(crate) const KEYRING_INEWS_USER: &str = "inews_username";
pub(crate) const KEYRING_INEWS_PASS: &str = "inews_password";

fn app_data_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .and_then(|d| d.config_dir().parent().map(std::path::Path::to_path_buf))
}

pub(crate) fn app_subdir(name: &str) -> Option<std::path::PathBuf> {
    app_data_dir().map(|d| d.join(name))
}

pub(crate) fn state_file(name: &str) -> Option<std::path::PathBuf> {
    app_subdir("state").map(|d| d.join(name))
}

pub(crate) fn config_file(name: &str) -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("tw", "ebc", "news-script-tool")
        .map(|d| d.config_dir().join(name))
}

pub(crate) fn log_decision(line: &str) {
    if let Some(dir) = app_subdir("logs") {
        inews::append_log(&dir, line);
    }
}

pub(crate) fn atomic_write(path: &std::path::Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("建立 {} 失敗：{e}", parent.display()))?;
    }
    let tmp_name = format!(
        "{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp")
    );
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, content)
        .map_err(|e| format!("寫入 {} 失敗：{e}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))
}

pub(crate) fn read_optional_file(path: Option<std::path::PathBuf>) -> Result<Option<String>, String> {
    match path {
        Some(p) if p.exists() => std::fs::read_to_string(p).map(Some).map_err(|e| e.to_string()),
        _ => Ok(None),
    }
}

pub(crate) fn keyring_get(user: &str) -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, user)
        .ok()?
        .get_password()
        .ok()
        .filter(|v| !v.is_empty())
}

pub(crate) fn keyring_set(user: &str, value: &str) -> Result<(), String> {
    keyring::Entry::new(KEYRING_SERVICE, user)
        .and_then(|e| e.set_password(value))
        .map_err(|e| e.to_string())
}

pub(crate) fn keyring_delete(user: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, user).map_err(|e| e.to_string())?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn api_key_from_keyring() -> Option<String> {
    keyring_get(KEYRING_USER).filter(|k| !k.trim().is_empty())
}

pub(crate) fn resolve_api_key() -> Option<String> {
    api_key_from_keyring().or_else(gemini::api_key_from_env)
}

pub(crate) fn inews_credentials() -> Result<inews::Credentials, String> {
    match (keyring_get(KEYRING_INEWS_USER), keyring_get(KEYRING_INEWS_PASS)) {
        (Some(user), Some(pass)) => Ok(inews::Credentials { user, pass }),
        _ => Err("尚未設定 iNEWS 帳號密碼，請到設定頁輸入。".to_string()),
    }
}

pub(crate) fn load_config_from_disk_or_default() -> Config {
    let mut loaded_ok = true;
    let mut cfg = match config_file("config.toml") {
        Some(path) if path.exists() => match news_script_core::config::load_from_path(&path) {
            Ok(c) => c,
            Err(e) => {
                // 絕不靜默覆寫損毀設定：先備份 .bad.<stamp> 再退回預設值。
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

    // 既有設定檔會遮蔽新版預設清單，啟動時執行 migrate 補齊並立即寫回。
    if news_script_core::config::migrate(&mut cfg) && loaded_ok {
        if let Some(path) = config_file("config.toml") {
            if let Err(e) = news_script_core::config::save_to_path(&cfg, &path) {
                eprintln!("[設定] 寫回升級後設定檔失敗：{e}");
            }
        }
    }
    cfg
}

#[tauri::command]
pub fn get_config(window: tauri::Window, state: tauri::State<AppState>) -> Result<Config, String> {
    require_main_window(&window)?;
    Ok(lock_or_recover(&state.config).clone())
}

pub(crate) fn validate_config(config: &Config) -> Result<(), String> {
    regex::Regex::new(&config.filter.title_tag_pattern)
        .map_err(|e| format!("標題標記樣式（regex）錯誤：{e}"))?;
    regex::Regex::new(&config.filter.title_tag_fallback_pattern)
        .map_err(|e| format!("標題標記備援樣式（regex）錯誤：{e}"))?;
    if config.inews.server.trim().is_empty() {
        return Err("iNEWS 伺服器不能是空白".to_string());
    }
    news_script_core::config::validate_endpoint_fields(config)?;
    crate::collab_bridge::validate_collab_url(&config.inews.collab_url)?;
    if config.inews.poll_seconds < 3 {
        return Err("iNEWS 自動刷新間隔至少 3 秒".to_string());
    }
    if chrono::NaiveTime::parse_from_str(config.inews.broadcast_day_start.trim(), "%H:%M").is_err()
    {
        return Err(format!(
            "播出日分界「{}」格式錯誤，要寫成 HH:MM，例：02:00",
            config.inews.broadcast_day_start
        ));
    }
    for (from, to) in &config.inews.slot_spans {
        if news_script_core::inews::show_start(from).is_none()
            || news_script_core::inews::show_start(to).is_none()
        {
            return Err(format!(
                "跨節合併「{from}={to}」格式錯誤，要寫成 4 位數節次，例：1200=1400"
            ));
        }
    }
    Ok(())
}

fn save_config_inner(state: &tauri::State<AppState>, config: Config) -> Result<(), String> {
    validate_config(&config)?;
    let path = config_file("config.toml").ok_or_else(|| "找不到設定檔存放路徑".to_string())?;
    news_script_core::config::save_to_path(&config, &path).map_err(|e| e.to_string())?;
    *lock_or_recover(&state.config) = config;
    Ok(())
}

#[tauri::command]
pub fn save_config(
    window: tauri::Window,
    state: tauri::State<AppState>,
    config: Config,
) -> Result<(), String> {
    require_main_window(&window)?;
    save_config_inner(&state, config)
}

#[tauri::command]
pub fn reset_config(window: tauri::Window, state: tauri::State<AppState>) -> Result<Config, String> {
    require_main_window(&window)?;
    let mut default = Config::default();
    // 寫入目前版本號（非 0），避免下次開機重跑 migrate 補回已還原刪除的預設項。
    news_script_core::config::migrate(&mut default);
    save_config_inner(&state, default.clone())?;
    Ok(default)
}

/// 匯出團隊共用設定範本（`.toml`）：不含帳密，並自動清除本機角色開關與單機路徑。
#[tauri::command]
pub async fn export_config_template(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    let content = {
        let cfg = lock_or_recover(&state.config);
        news_script_core::config::export_template_toml(&cfg).map_err(|e| e.to_string())?
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name("news-script-tool-settings.toml")
        .add_filter("TOML 設定範本", &["toml"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    let Some(p) = picked else {
        return Ok(None);
    };
    let path_buf = p.into_path().map_err(|e| e.to_string())?;
    atomic_write(&path_buf, &content)?;
    let shown = path_buf.display().to_string();
    log_decision(&format!("[設定] 已匯出設定範本：{shown}"));
    Ok(Some(shown))
}

/// 讀取並合併團隊共用設定範本（`.toml`）：保留本機角色開關、單機路徑與現有憑證。
/// 本指令不直接寫入設定檔，交由前端在端點有變更時先請使用者確認，確認後再呼叫 `save_config`。
#[tauri::command]
pub async fn import_config_template(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<Config>, String> {
    require_main_window(&window)?;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .add_filter("TOML 設定範本", &["toml"])
        .pick_file(move |path| {
            let _ = tx.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    let Some(p) = picked else {
        return Ok(None);
    };
    let path_buf = p.into_path().map_err(|e| e.to_string())?;
    let raw = std::fs::read_to_string(&path_buf)
        .map_err(|e| format!("讀不到設定範本 {}：{e}", path_buf.display()))?;
    let imported = news_script_core::config::load_from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("設定範本格式錯誤（未套用任何變更）：{e}"))?;
    let current = lock_or_recover(&state.config).clone();
    let merged = news_script_core::config::merge_imported_template(&current, &imported);
    validate_config(&merged)?;
    Ok(Some(merged))
}

/// 寫入進度跨輪存檔（`write-session.json`），內容由前端決定。
#[tauri::command]
pub fn load_write_session(window: tauri::Window) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    read_optional_file(state_file("write-session.json"))
}

#[tauri::command]
pub fn save_write_session(window: tauri::Window, json: String) -> Result<(), String> {
    require_main_window(&window)?;
    let path = state_file("write-session.json").ok_or_else(|| "找不到狀態存放路徑".to_string())?;
    atomic_write(&path, &json)
}

/// 晚報卡片存檔（`evening.json`），內容為前端自管的不透明 JSON。
#[tauri::command]
pub fn load_evening_state(window: tauri::Window) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    read_optional_file(config_file("evening.json"))
}

#[tauri::command]
pub fn save_evening_state(window: tauri::Window, json: String) -> Result<(), String> {
    require_main_window(&window)?;
    let path = config_file("evening.json").ok_or_else(|| "找不到設定檔存放路徑".to_string())?;
    atomic_write(&path, &json)
}

#[tauri::command]
pub fn append_decision_log(window: tauri::Window, line: String) -> Result<(), String> {
    require_main_window(&window)?;
    let line: String = line.replace(['\r', '\n'], " ").trim().chars().take(500).collect();
    if line.is_empty() {
        return Ok(());
    }
    let dir = app_subdir("logs").ok_or_else(|| "找不到紀錄資料夾路徑".to_string())?;
    inews::append_log(&dir, &line);
    Ok(())
}

#[tauri::command]
pub fn open_inews_log_folder(window: tauri::Window) -> Result<String, String> {
    require_main_window(&window)?;
    let dir = app_subdir("logs").ok_or_else(|| "找不到紀錄資料夾路徑".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("建立紀錄資料夾失敗：{e}"))?;
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("開啟資料夾失敗：{e}"))?;
    Ok(dir.display().to_string())
}
