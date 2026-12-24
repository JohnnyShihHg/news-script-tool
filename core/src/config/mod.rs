mod app_settings;
mod migrate;
mod rules;

pub use app_settings::{CutConfig, DividerPosition, GeminiSettingsConfig, ImportConfig, InewsConfig, UiConfig};
pub use migrate::migrate;
pub use rules::{
    AmbiguousStyle, AnnotationsConfig, CleanConfig, EveningConfig, FilterConfig, MarkersConfig,
    OutputConfig, PunctuationConfig,
};

#[cfg(test)]
use migrate::LEGACY_TITLE_TAG_FALLBACK_PATTERN;
#[cfg(test)]
use rules::default_title_tag_fallback_pattern;

use serde::{Deserialize, Serialize};

/// Bump whenever new entries are added to a list field that users already have on disk. See `migrate`.
pub const CURRENT_CONFIG_VERSION: u32 = 19;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// 0 means "written before migrations existed".
    #[serde(default)]
    pub config_version: u32,
    #[serde(default)]
    pub filter: FilterConfig,
    #[serde(default)]
    pub clean: CleanConfig,
    #[serde(default)]
    pub markers: MarkersConfig,
    #[serde(default)]
    pub punctuation: PunctuationConfig,
    #[serde(default)]
    pub output: OutputConfig,
    #[serde(default)]
    pub gemini: GeminiSettingsConfig,
    #[serde(default)]
    pub import: ImportConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub annotations: AnnotationsConfig,
    #[serde(default)]
    pub evening: EveningConfig,
    #[serde(default)]
    pub inews: InewsConfig,
    #[serde(default)]
    pub cut: CutConfig,
}

pub fn load_from_str(s: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(s)
}

pub fn load_from_path(path: &std::path::Path) -> std::io::Result<Config> {
    let s = std::fs::read_to_string(path)?;
    load_from_str(&s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub fn save_to_path(cfg: &Config, path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = toml::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // 原子寫檔：先寫同資料夾 .tmp 再 rename，避免寫到一半斷電／當機留下半截損毀的 config.toml。
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, path)
}

/// 產出可分享給其他電腦的設定範本：
/// 保留所有共用規則、節次、晚報、標點、協作網址／房間與剪輯共用位址；
/// 清除本機角色開關與單機路徑（帳密與 API Key 存於 OS 憑證管理員，本來就不在 `Config` 內）。
pub fn export_template(cfg: &Config) -> Config {
    let defaults = Config::default();
    let mut out = cfg.clone();
    out.inews.auto_write = false;
    out.inews.observe_only = false;
    out.ui.open_collab_on_start = false;
    out.ui.auto_refresh_on_start = false;
    out.import.default_folder = String::new();
    out.cut.enabled = false;
    out.cut.root = defaults.cut.root;
    out.cut.program_dir = String::new();
    out.cut.python = String::new();
    out.cut.ffmpeg = String::new();
    out.cut.preview_dir = String::new();
    out
}

/// 產出含交接說明註解的設定範本 TOML 字串。
pub fn export_template_toml(cfg: &Config) -> Result<String, toml::ser::Error> {
    let body = toml::to_string_pretty(&export_template(cfg))?;
    Ok(format!(
        "# 新聞文稿整理工具 — 團隊共用設定範本\n\
         # 說明：不含任何帳號密碼或 API Key，且已自動清除本機角色開關與單機路徑。\n\
         # 到新電腦的「設定 → 設定範本與交接 → 匯入設定範本」選擇此檔即可套用；\n\
         # 匯入後只需另填 iNEWS 帳號密碼、Gemini API Key，並決定本機角色開關即可。\n\n\
         {body}"
    ))
}

/// 將匯入的設定範本合併到本機目前設定：
/// 套用所有共用規則（先跑 `migrate` 補齊新版預設項），保留本機角色開關與單機路徑；
/// 剪輯共用位址僅在範本非空白時覆寫，避免匯入純文稿範本時清掉本機既有剪輯位址。
pub fn merge_imported_template(current: &Config, imported: &Config) -> Config {
    let mut merged = imported.clone();
    migrate(&mut merged);

    merged.inews.auto_write = current.inews.auto_write;
    merged.inews.observe_only = current.inews.observe_only;
    merged.ui.open_collab_on_start = current.ui.open_collab_on_start;
    merged.ui.auto_refresh_on_start = current.ui.auto_refresh_on_start;
    merged.import.default_folder = current.import.default_folder.clone();

    merged.cut.enabled = current.cut.enabled;
    merged.cut.root = current.cut.root.clone();
    merged.cut.program_dir = current.cut.program_dir.clone();
    merged.cut.python = current.cut.python.clone();
    merged.cut.ffmpeg = current.cut.ffmpeg.clone();
    merged.cut.preview_dir = current.cut.preview_dir.clone();

    for (dst, cur) in [
        (&mut merged.cut.recording_root, &current.cut.recording_root),
        (&mut merged.cut.tape_dir, &current.cut.tape_dir),
        (&mut merged.cut.rundown_url, &current.cut.rundown_url),
        (&mut merged.cut.bar_png, &current.cut.bar_png),
        (&mut merged.cut.deliver_root, &current.cut.deliver_root),
    ] {
        if dst.trim().is_empty() && !cur.trim().is_empty() {
            *dst = cur.clone();
        }
    }
    merged
}

/// 驗證外部連線設定欄位：擋掉 FTP 設定內的換行與 NUL 控制字元（`\r`/`\n`/`\0`），
/// 並驗證 `gemini.model` 僅含合法 URL 路徑字元（英數字、`-`、`.`、`_`，不可含 `..` 或以 `.` 開頭）。
pub fn validate_endpoint_fields(cfg: &Config) -> Result<(), String> {
    for (label, value) in [
        ("伺服器", cfg.inews.server.as_str()),
        ("節次路徑", cfg.inews.root.as_str()),
        ("Queue", cfg.inews.queue.as_str()),
        ("預列清單 Queue", cfg.inews.prelist_queue.as_str()),
        ("晚報節次", cfg.evening.inews_show.as_str()),
    ] {
        if value.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
            return Err(format!("iNEWS {label} 不可包含換行或控制字元"));
        }
    }
    let model = cfg.gemini.model.as_str();
    let model_ok = !model.is_empty()
        && !model.starts_with('.')
        && !model.contains("..")
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'));
    if !model_ok {
        return Err(format!(
            "Gemini 模型名稱格式錯誤（只能包含英數字、-、.、_）：{model}"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/config.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/config_migration.rs"]
mod migration_tests;
