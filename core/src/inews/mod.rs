//! iNEWS FTP 匯入的純函式部分：NSML → 「匯出延伸文稿」txt、LIST 解析、節次選擇、
//! 截止點、累積時間與已播出判斷（輸出需與 iNEWS 手動匯出位元組完全相同）。

mod nsml;
mod planner;
mod selection;

pub use nsml::{
    format_cume, format_date, format_duration, html_decode, nsml_to_text, parse_hard_time,
    parse_list, parse_list_line, parse_nsml, story_to_text, FieldKind, ListEntry, ListKind,
    NsmlStory, HEADER_FIELDS,
};
pub use planner::{
    earlier_windows, plan_slots, slot_start, sweep_target, Plan, ShowProbe, SkipReason, Slot,
    StartSource, Window, START_EARLY_LIMIT, START_LATE_LIMIT,
};
pub use selection::{
    compute_cume, find_cutoff, hold_after_open_live, hold_preview_teasers, is_aired,
    recheck_skip_reason, select_rows, CutoffRule, MarkerCutoff, OpenLiveHold, RecheckSkip,
    RowFate, RundownRow, Selection, LIVE_STYLES, RECHECK_POST_END_GRACE_SECS, RESIDUAL_SECONDS,
};

#[cfg(test)]
use selection::is_ending_row;

use std::collections::HashMap;

pub(super) const DAY: i64 = 86_400;

/// 當天第幾秒 → `HH:mm:ss`。超過一天的部分繞回（午夜那節的時鐘會跑過 86400）。
pub fn format_clock(secs: i64) -> String {
    let s = secs.rem_euclid(DAY);
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// 1970-01-01 起算的天數 → (年, 月, 日)。Howard Hinnant 的 civil_from_days。
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Unix 秒 → 台北時間（UTC+8）`(年, 月, 日, 時, 分, 秒)`。
pub(crate) fn taipei_ymdhms(unix: i64) -> (i64, u32, u32, u32, u32, u32) {
    let local = unix + 8 * 3600;
    let (y, m, d) = civil_from_days(local.div_euclid(DAY));
    let s = local.rem_euclid(DAY);
    (y, m, d, (s / 3600) as u32, ((s / 60) % 60) as u32, (s % 60) as u32)
}

/// `0900` → 32400。只認 4 位數 HHMM；`2400` 是午夜那節，排序時當 `0000`（0 秒）。
pub fn show_start(name: &str) -> Option<u32> {
    if name.len() != 4 || !name.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h: u32 = name[..2].parse().ok()?;
    let m: u32 = name[2..].parse().ok()?;
    if h > 24 || m >= 60 || (h == 24 && m != 0) {
        return None;
    }
    Some((h % 24) * 3600 + m * 60)
}

/// 節次資料夾名稱的小時（`0800` → `08`），分隔線用。2400 回 `24`。
pub fn show_hour_label(name: &str) -> String {
    name.get(..2).unwrap_or(name).to_string()
}

/// `t` 加減整天，取最接近 `anchor` 的那個值。午夜那節的時間會橫跨 0 點，要先拉到同一天才能比大小。
pub fn unwrap_near(t: i64, anchor: i64) -> i64 {
    let mut d = (t - anchor).rem_euclid(DAY);
    if d > DAY / 2 {
        d -= DAY;
    }
    anchor + d
}

/// 匯入時用的檔名：標題加 `.txt`，同名的加 `_2`、`_3`。檔名不能有的字元換成 `_`。
pub fn unique_file_names(titles: &[String]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    titles
        .iter()
        .map(|t| {
            let clean: String = t
                .trim()
                .chars()
                .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
                .collect();
            let base = if clean.is_empty() { "未命名".to_string() } else { clean };
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                format!("{base}.txt")
            } else {
                format!("{base}_{n}.txt")
            }
        })
        .collect()
}

/// 分隔線：`{hh}` 換成節次小時（`08`），`{show}` 換成資料夾名稱（`0800`）。
pub fn format_divider(format: &str, show: &str) -> String {
    format.replace("{hh}", &show_hour_label(show)).replace("{show}", show)
}

#[cfg(test)]
#[path = "../../tests/unit/inews.rs"]
mod tests;
