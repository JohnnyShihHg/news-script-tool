use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeminiSettingsConfig {
    pub model: String,
    /// Max entries per 產生關鍵字 run to avoid hitting the per-minute API rate cap.
    #[serde(default = "default_keyword_max_per_run")]
    pub max_per_run: usize,
}

fn default_keyword_max_per_run() -> usize {
    15
}

impl Default for GeminiSettingsConfig {
    fn default() -> Self {
        Self { model: "gemini-3.5-flash-lite".into(), max_per_run: default_keyword_max_per_run() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ImportConfig {
    /// Empty string means "no default set" — the user must pick a folder each time.
    pub default_folder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Colour theme id (`[data-theme]` in styles.css), persisted across restarts.
    pub theme: String,
    #[serde(default)]
    pub open_collab_on_start: bool,
    #[serde(default)]
    pub auto_refresh_on_start: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { theme: "light".into(), open_collab_on_start: false, auto_refresh_on_start: false }
    }
}

/// 剪輯頁設定（預設隱藏；空白欄位改讀自動剪輯資料夾 `config.json` 或內建元件，不寫入內部路徑）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CutConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_cut_root")]
    pub root: String,
    #[serde(default)]
    pub program_dir: String,
    /// 空白＝內建剪輯元件 Python（避開 Microsoft Store `python` 空殼）。
    #[serde(default)]
    pub python: String,
    #[serde(default)]
    pub ffmpeg: String,
    #[serde(default)]
    pub recording_root: String,
    #[serde(default)]
    pub tape_dir: String,
    #[serde(default)]
    pub rundown_url: String,
    #[serde(default)]
    pub bar_png: String,
    #[serde(default)]
    pub deliver_root: String,
    #[serde(default)]
    pub preview_dir: String,
}

fn default_cut_root() -> String {
    r"E:\自動剪輯".into()
}

impl Default for CutConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            root: default_cut_root(),
            program_dir: String::new(),
            python: String::new(),
            ffmpeg: String::new(),
            recording_root: String::new(),
            tape_dir: String::new(),
            rundown_url: String::new(),
            bar_png: String::new(),
            deliver_root: String::new(),
            preview_dir: String::new(),
        }
    }
}

/// Where 節次分隔線 goes relative to the show it labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DividerPosition {
    After,
    Before,
}

/// 從 iNEWS FTP 自動匯入設定（帳號密碼存於系統憑證管理員，不寫入設定檔）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InewsConfig {
    pub server: String,
    pub port: u16,
    pub root: String,
    pub queue: String,
    pub poll_seconds: u32,
    pub lead_minutes: u32,
    pub include_floated: bool,
    pub cutoff_preview_keyword: String,
    pub cutoff_page_prefix: String,
    pub divider_format: String,
    pub divider_position: DividerPosition,
    pub auto_write: bool,
    /// 僅刷新比對與記 `[別台寫入]`，不寫入、不校正、不產關鍵字。
    pub observe_only: bool,
    /// 空白 cume-time 填入推算累積時間；關閉時與手動匯出位元組完全相同。
    pub fill_computed_time: bool,
    /// 跨節合併（`1200 = 1400` 跳過 1300）。
    pub slot_spans: BTreeMap<String, String>,
    pub sweep_delay_minutes: u32,
    /// 標記式截止（預設關閉，改用時間判斷避免跨節 rundown 被中間 CM 切斷）。
    pub cutoff_by_marker: bool,
    /// 播出日分界（`02:00`）：00:00～01:59 歸前一天。
    pub broadcast_day_start: String,
    pub auto_date_header: bool,
    pub cross_day_title_match: bool,
    /// 0:00 直進／LIVE 播出後暫緩後續列，直到下一個硬時間或逾時上限。
    pub hold_after_open_live: bool,
    pub open_live_max_minutes: u32,
    /// 緊接在有稿節次後面的空節次當作停播節次（使前一節在該處結束）。
    pub off_air_on_empty: bool,
    pub programs: BTreeMap<String, String>,
    pub program_divider_format: String,
    pub correct_time: bool,
    pub correct_time_stable_rounds: u32,
    /// 新舊時間差超過此上限不改（防挪稿重播覆寫上一次播出紀錄）。
    pub correct_time_max_delta_minutes: u32,
    pub write_stable_rounds: u32,
    pub anomaly_threshold_seconds: u32,
    pub anomaly_quiet_rounds: u32,
    pub anomaly_max_cooldown_minutes: u32,
    pub recheck_interval_minutes: u32,
    pub unknown_review: bool,
    pub unknown_review_sound: bool,
    pub unknown_review_sound_kind: String,
    pub unknown_review_volume: u32,
    pub prelist_queue: String,
    pub write_start: String,
    pub bulk_change_lines: u32,
    pub bulk_change_wait_seconds: u64,
    #[serde(default)]
    pub collab_url: String,
    #[serde(default)]
    pub collab_room: String,
}

impl Default for InewsConfig {
    fn default() -> Self {
        Self {
            server: "inews".into(),
            port: 21,
            root: "51新聞台.SHOWS".into(),
            queue: "ONAIR".into(),
            poll_seconds: 10,
            lead_minutes: 5,
            include_floated: false,
            cutoff_preview_keyword: "預告".into(),
            cutoff_page_prefix: "=".into(),
            divider_format: "==== {hh} ====".into(),
            divider_position: DividerPosition::After,
            auto_write: false,
            observe_only: false,
            fill_computed_time: true,
            slot_spans: [("1200", "1400"), ("1800", "2000"), ("2000", "2200")]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            sweep_delay_minutes: 5,
            cutoff_by_marker: false,
            broadcast_day_start: "02:00".into(),
            auto_date_header: true,
            cross_day_title_match: true,
            hold_after_open_live: true,
            open_live_max_minutes: 30,
            off_air_on_empty: true,
            programs: [("關鍵KS".to_string(), "關鍵時刻".to_string())].into_iter().collect(),
            program_divider_format: "==== {hh} {name} ====".into(),
            correct_time: true,
            correct_time_stable_rounds: 2,
            correct_time_max_delta_minutes: 10,
            write_stable_rounds: 2,
            anomaly_threshold_seconds: 120,
            anomaly_quiet_rounds: 3,
            anomaly_max_cooldown_minutes: 15,
            recheck_interval_minutes: 30,
            unknown_review: true,
            unknown_review_sound: true,
            unknown_review_sound_kind: "double".into(),
            unknown_review_volume: 60,
            prelist_queue: "51新聞台.STORIES.LOCAL.APPR".into(),
            write_start: "07:00".into(),
            bulk_change_lines: 20,
            bulk_change_wait_seconds: 60,
            collab_url: String::new(),
            collab_room: String::new(),
        }
    }
}
