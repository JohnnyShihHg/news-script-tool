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
pub const CURRENT_CONFIG_VERSION: u32 = 18;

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

#[cfg(test)]
#[path = "../../tests/unit/config.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/config_migration.rs"]
mod migration_tests;
