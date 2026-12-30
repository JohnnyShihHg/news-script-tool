mod everyday;
mod sections;
mod time_fix;
mod write_evening;

pub use everyday::{
    match_entry, match_entry_in_range, match_entry_in_show, match_in_days, match_slug, EntryQuery,
};
pub use sections::{
    date_section, day_sections, extract_doc_titles, merge_doc_titles, normalize_title, prelist_lines,
    prelist_wanted, previous_day_lines, show_divider_key, DaySections, DocTitleEntry,
};
pub use time_fix::{plan_time_corrections, stable_corrections, streak_key, TimeCorrection, TimePlan, TimeRow, TimeStreaks};
pub use write_evening::{
    filter_write_parts, filter_write_parts_with_prelist, match_evening, EveningMatch, EveningStatus,
    WriteFilter, WritePart,
};

#[cfg(test)]
use sections::date_divider;

use crate::text_fold::fold_whitespace;
use once_cell::sync::Lazy;
use regex::Regex;

pub(super) static BRACKET_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\(([^()]*)\)").unwrap());
pub(super) static SHORT_NUMBER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:^|\D)(\d{1,2})(?:\D|$)").unwrap());
pub(super) static GRAB_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"抓\s*新?\s*(\d{1,4})(?:\D|$)").unwrap());
pub(super) static TEL_MARKER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\(\s*TEL\s*\)").unwrap());

/// Status of one iNews slug against the work-doc text, per spec §6.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum MatchStatus {
    /// Not found in the doc at all — today's news to cut.
    #[default]
    ToCut,
    /// Found with no prefix (or `(抓新)` matching the same time/airing) — already in doc, never re-written.
    InDoc,
    /// Found with a refresh keyword prefix (e.g. "抓新") — flagged to re-paste.
    KeepRefresh,
    /// Found with some other non-empty prefix before it — already handled, drop it.
    Removed,
    /// 今天段落最前面的預列區（日期分隔線到第一條節次分隔線之間）裡，slug 前面是 `(X)` 的稿：
    /// 播出時照常完整寫入一次並加 `(X)`，寫過之後自然變成 `Removed`。
    PreListed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchResult {
    pub status: MatchStatus,
    /// The doc line that matched, if any.
    pub matched_line: Option<String>,
    /// Match came from the previous day's section (same slug and title): re-run, not new.
    pub cross_day: bool,
    /// 命中行確實屬於「本節次」寫入紀錄（`InDoc` 或同事已加領稿代號如 `U`/`UP`/`kk` 的 `Removed`，
    /// 非前節遺留、非未到點 `(抓18)`、非不上網標記），供 `[別台寫入]` 通知剪輯且防誤送舊稿。
    pub same_show_in_doc: bool,
    /// 今天文件裡在命中行之前的同 slug 抓新行數（僅當 `same_show_in_doc` 且狀態為 `InDoc`/`Removed` 時計算）。
    /// 讓錯過短暫 `keep_refresh` 視窗的其他電腦也能辨識該則剛經歷抓新重寫並補記 `[別台寫入] ... ｜抓新`。
    pub prior_refresh_count: u32,
}

/// 一節的範圍，判斷沒帶時間的抓新行是不是「同一次播出」；合併時段依整點再切開。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShowRange {
    pub show: String,
    /// 節次整點（當天第幾秒），把時間拉到同一條時間軸用。
    pub nominal: u32,
    /// 範圍（節次時間軸上的秒數）：開始 ～ 結束（不含）。
    pub start: i64,
    pub end: i64,
    /// 合併進來的節次整點（時間軸上的秒數，由小到大）：範圍在這些地方再切開。
    pub splits: Vec<i64>,
}

impl ShowRange {
    /// 時間落在範圍裡的第幾段；範圍外回 None。
    fn piece(&self, secs: i64) -> Option<usize> {
        let t = crate::inews::unwrap_near(secs, self.nominal as i64);
        (self.start..self.end).contains(&t).then(|| self.splits.iter().filter(|&&s| t >= s).count())
    }

    /// 兩個時間（當天秒數）是不是同一節的同一段。
    pub fn same_airing(&self, a: i64, b: i64) -> bool {
        matches!((self.piece(a), self.piece(b)), (Some(x), Some(y)) if x == y)
    }

    /// 時間（當天秒數）是不是落在本節次範圍內（含跨午夜展開）。
    pub fn contains_secs(&self, secs: i64) -> bool {
        let t = crate::inews::unwrap_near(secs, self.nominal as i64);
        (self.start..self.end).contains(&t)
    }

    /// 協作文件那一行的時間（`line_secs`）是不是屬於這則所在節次的寫入紀錄。
    /// - 一般單小時節次（`splits` 空）：落在 `[start, end)` 即屬本節次。
    /// - 合併兩小時節次（例 1200 併入 1300）：同段（`same_airing`）或與 rundown 時間相距
    ///   15 分鐘內（容許跨整點界線微調，例 12:58 ↔ 13:01）算同一次，排除跨一小時重播（12:05 ↔ 13:30）。
    pub fn same_show_time(&self, line_secs: i64, entry_secs: Option<i64>) -> bool {
        if !self.contains_secs(line_secs) {
            return false;
        }
        if self.splits.is_empty() {
            return true;
        }
        let Some(e) = entry_secs else {
            return true;
        };
        if self.same_airing(e, line_secs) {
            return true;
        }
        let ae = crate::inews::unwrap_near(e, self.nominal as i64);
        let al = crate::inews::unwrap_near(line_secs, self.nominal as i64);
        (ae - al).abs() <= 15 * 60
    }

    /// 節次分隔線小時（0..=24，如 `==== 15 ====` → 15、`==== 24 ====` → 24）是否涵蓋於本節次。
    pub fn covers_divider_hour(&self, hour: u32) -> bool {
        let h = hour % 24;
        if h == (self.nominal / 3600) % 24 {
            return true;
        }
        self.contains_secs(h as i64 * 3600)
    }
}

/// 時間換成「播出日裡的第幾分鐘」：02:00 為一天起點（0100 留到 02:00 給延棚）；25 點＝隔天 01:00。
pub(super) fn broadcast_minute(hour: i64, minute: i64) -> i64 {
    (hour * 60 + minute - 120).rem_euclid(24 * 60)
}

/// Whether the prefix marks a re-grab: refresh keyword or bracketed 1-2 digit hour (`(19)`, `(X/19)`).
pub(super) fn is_refresh_prefix(prefix: &str, refresh_keywords: &[String]) -> bool {
    let lower = prefix.to_lowercase();
    refresh_keywords.iter().any(|k| {
        let k = fold_whitespace(k).to_lowercase();
        !k.is_empty() && lower.contains(k.as_str())
    }) || BRACKET_RE.captures_iter(prefix).any(|c| SHORT_NUMBER_RE.is_match(&c[1]))
}

/// 抓新標記帶的時間（`(抓18)`、`(抓1830)`、`(19)`、`(25)`）→ 播出日分鐘數；無時間回 None。
pub(super) fn refresh_marker_minute(prefix: &str) -> Option<i64> {
    let digits = GRAB_RE.captures(prefix).map(|c| c[1].to_string()).or_else(|| {
        BRACKET_RE
            .captures_iter(prefix)
            .find_map(|b| SHORT_NUMBER_RE.captures(&b[1]).map(|c| c[1].to_string()))
    })?;
    let n: i64 = digits.parse().ok()?;
    let (hour, minute) = if digits.len() <= 2 { (n, 0) } else { (n / 100, n % 100) };
    (hour <= 30 && minute < 60).then(|| broadcast_minute(hour, minute))
}

/// 工具寫在電連類 slug 前面的 `(TEL)` 不算「已處理前綴」，以免下一輪誤判成已剔除（晚報照舊算括號標記）。
pub(super) fn strip_tel_marker(prefix: &str) -> String {
    TEL_MARKER_RE.replace_all(prefix, "").trim().to_string()
}

/// 同事領稿／上傳的純英數短代號（如 `U`、`UP`、`kk`、`k`、`YH`、`00`），不含括號、連字號、中文字或剔除字（`X`/`XX`/`NO`/`NG`）。
/// 用於本機暫停錯過無前綴階段時，仍能辨識本節次已被別台寫入並領稿的稿件以補記 `[別台寫入]`。
pub(super) fn is_claim_prefix(prefix: &str) -> bool {
    let s = prefix.trim();
    if !(1..=4).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    !matches!(s.to_ascii_lowercase().as_str(), "x" | "xx" | "no" | "ng" | "del" | "skip")
}

/// slug 結尾之後的字元是否屬於邊界：只擋緊接 ASCII 數字或 `-`（例 `某案1800-1`、`某案18001`），
/// 放行緊接樣式或括號（`某案1800短sot`、`某案1800SOT`、`某案1800(…)`），避免漏認重複寫入。
fn is_slug_end_boundary(next: Option<char>) -> bool {
    !next.is_some_and(|c| c.is_ascii_digit() || c == '-')
}

/// 在已折半形的 `hay` 找第一個通過結尾邊界檢查的 `needle` 起始 byte index。
pub(super) fn find_slug_in_folded(hay: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    hay.match_indices(needle).find_map(|(idx, _)| {
        let next = hay[idx + needle.len()..].chars().next();
        is_slug_end_boundary(next).then_some(idx)
    })
}

/// `HH:MM:SS` → 秒。
pub(super) fn clock_secs(s: &str) -> Option<i64> {
    let p: Vec<i64> = s.trim().split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    match p[..] {
        [h, m, s] if m < 60 && s < 60 => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/doc_match_evening.rs"]
mod evening_tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_everyday.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_day.rs"]
mod day_tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_time.rs"]
mod time_tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_write_filter.rs"]
mod write_filter_tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_prelist.rs"]
mod prelist_tests;

#[cfg(test)]
#[path = "../../tests/unit/doc_match_same_show.rs"]
mod same_show_in_doc_tests;
