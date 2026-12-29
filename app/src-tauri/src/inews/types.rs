//! iNEWS 匯入對外 DTO 與模組間共用狀態型別。

use news_script_core::config::InewsConfig;
use news_script_core::doc_match::TimeRow;
use news_script_core::guard::Hold;
use news_script_core::inews::{self, ListEntry, NsmlStory};
use news_script_core::rundown::RundownStory;
use news_script_core::search::SearchEntry;
use serde::Serialize;
use std::collections::HashSet;

#[derive(Clone)]
pub struct Credentials {
    pub user: String,
    pub pass: String,
}

pub(super) struct CachedStory {
    pub(super) story: NsmlStory,
    /// RETR 回來的原文：存進搜尋用本地紀錄，之後載入卡片不需重連。
    pub(super) raw: String,
}

/// 一個 queue 讀回來的樣子：rundown 順序的 (LIST 項目, 稿件)。
pub(super) type Rundown = Vec<(ListEntry, NsmlStory)>;

/// 定時複查（讀兩輪確認，順便校時）。
#[derive(Default)]
pub(super) struct RecheckState {
    pub(super) day: String,
    pub(super) last: Option<u32>,
    /// 0 = 等時間到；1 = 第一輪做完，下一輪做第二輪。
    pub(super) pass: u8,
    pub(super) shows: Vec<String>,
    pub(super) candidates: HashSet<String>,
}

pub(super) struct RecheckCtx<'a> {
    pub(super) cfg: &'a InewsConfig,
    pub(super) creds: &'a Credentials,
    pub(super) names: &'a [String],
    pub(super) now: u32,
    pub(super) plan: &'a inews::Plan,
    pub(super) closed_this_round: Option<&'a str>,
    pub(super) swept_for: Option<&'a str>,
}

/// 複查第二輪的結果，前端拿來找「寫過但已經不是已播出」的稿（疑似誤寫）。
#[derive(Serialize, Clone, Debug, Default)]
pub struct RecheckMeta {
    pub shows: Vec<String>,
    pub aired_keys: Vec<String>,
    /// 同上，換成「節次|slug」（key 會隨存檔更換）。
    pub aired_slugs: Vec<String>,
}

/// 跨輪自動刷新存檔：重開時僅接續同播出日的當節或上一節，不回頭補沒跟過的節次。
#[derive(Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedSession {
    pub day: String,
    pub last_show: Option<String>,
    pub swept_for: Option<String>,
    /// 這個播出日跟過的非停播節次（保留相容舊版存檔；定時複查改以 `swept_shows` 為準）。
    #[serde(default)]
    pub followed: Vec<String>,
    /// 已補掃但尚未完成協作文件比對的節次（重開後重新補回，避免漏記 `[別台寫入]`）。
    #[serde(default)]
    pub uncompared_sweeps: Vec<String>,
    /// 這個播出日實際完成延遲補掃的節次（僅這些節次可進定時複查）。
    #[serde(default)]
    pub swept_shows: Vec<String>,
    /// 這個播出日看過的「節次|slug」（重開接回，避免複查把已看過的舊稿全部當新稿）。
    #[serde(default)]
    pub seen_slugs: Vec<String>,
}

/// 一則被選中的稿件，給前端做單則變動偵測。
#[derive(Serialize, Clone, Debug)]
pub struct StoryMeta {
    pub file_name: String,
    pub key: String,
    pub version: String,
    pub cume: String,
    pub floated: bool,
    pub show: String,
    pub hold: Option<Hold>,
    pub recheck: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct InewsMeta {
    pub day: String,
    pub previous_show: Option<String>,
    /// 後端是否還會再補掃 `previous_show`（false 時前端不可持續卡在等上一節延遲補掃）。
    pub previous_sweep_pending: bool,
    pub show: String,
    pub show_label: String,
    pub queue_path: String,
    pub now: String,
    pub switched_early: bool,
    pub range_start: String,
    pub range_end: String,
    pub start_source: String,
    pub end_show: Option<String>,
    pub end_source: Option<String>,
    pub switched_from: Option<String>,
    pub closed_show: Option<String>,
    pub off_air: bool,
    pub program: Option<String>,
    pub program_divider: Option<String>,
    pub cutoff_rule: String,
    pub cutoff_title: Option<String>,
    pub list_count: usize,
    pub retrieved: usize,
    pub pending: usize,
    pub stories: Vec<StoryMeta>,
    pub events: Vec<String>,
    pub warnings: Vec<String>,
    pub resumed_show: Option<String>,
    pub time_rows: Vec<TimeRow>,
    pub cooling: bool,
    pub recheck: Option<RecheckMeta>,
}

/// 一整節 rundown 快照（剪輯工具 `rundown\YYYYMMDD.json` 用，僅排除廣告列和分隔列）。
pub struct ShowSnapshot {
    pub show: String,
    pub nominal: u32,
    pub stories: Vec<RundownStory>,
}

/// 搜尋用的本地紀錄裡的一節。
pub struct SearchShow {
    pub show: String,
    pub nominal: u32,
    pub stories: Vec<SearchRow>,
}

pub struct SearchRow {
    pub entry: SearchEntry,
    pub raw: Option<String>,
}

pub struct FetchResult {
    pub files: Vec<(String, String)>,
    pub meta: InewsMeta,
    pub rundown: Vec<ShowSnapshot>,
    pub search: Vec<SearchShow>,
    pub log_line: String,
    pub extra_logs: Vec<String>,
    pub anomaly_dump: Option<String>,
    pub ranges: Vec<news_script_core::doc_match::ShowRange>,
}

/// 手動匯入只讀目前節次；自動刷新才做換節最後同步與延遲補掃。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchMode {
    Manual,
    Auto { session_start: bool },
}
