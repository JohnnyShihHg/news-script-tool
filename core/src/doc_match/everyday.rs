use super::sections::{is_prelisted, normalize_title, show_divider_key, DaySections};
use super::{
    broadcast_minute, clock_secs, find_slug_in_folded, is_claim_prefix, is_refresh_prefix,
    refresh_marker_minute, strip_tel_marker, MatchResult, MatchStatus, ShowRange,
};
use crate::text_fold::{fold_whitespace, fold_whitespace_into};
use once_cell::sync::Lazy;
use regex::Regex;

static PADDED_TIME_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d{1,2}:\d{2}:\d{2}$").unwrap());
static TIME_AFTER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\d{1,2}:\d{2}:\d{2}").unwrap());

/// `HH:MM:SS` zero-padded to 8 chars, or None if `s` is not a time.
fn padded_time(s: &str) -> Option<String> {
    let s = s.trim();
    PADDED_TIME_RE.is_match(s).then(|| format!("{s:0>8}"))
}

/// The first `HH:MM:SS` on a doc line after the slug.
fn time_after(hay: &str) -> Option<String> {
    TIME_AFTER_RE.find(hay).and_then(|m| padded_time(m.as_str()))
}

/// Classify one slug against the work-doc text, ignoring time. See `match_entry`.
pub fn match_slug(slug: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry(slug, "", doc_text, refresh_keywords)
}

/// Classify one entry (slug + 累積時間) against the work-doc text.
/// Takes the **last** matching line (so a later plain write overrides an earlier `(抓新)`).
/// A `(抓新)` line with the same time reads as already in doc unless a newer time arrives.
pub fn match_entry(slug: &str, time: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry_in_range_with_divider(slug, time, "", None, crate::config::DividerPosition::Before, doc_text, refresh_keywords)
}

/// `match_entry`，帶節次名稱（無累積時間時供 `(抓18)` 比對節次）。
pub fn match_entry_in_show(slug: &str, time: &str, show: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry_in_range_with_divider(slug, time, show, None, crate::config::DividerPosition::Before, doc_text, refresh_keywords)
}

/// `match_entry_in_show`，帶節次範圍（判斷無時間抓新行是否同一次播出）。
pub fn match_entry_in_range(
    slug: &str,
    time: &str,
    show: &str,
    range: Option<&ShowRange>,
    doc_text: &str,
    refresh_keywords: &[String],
) -> MatchResult {
    match_entry_in_range_with_divider(
        slug,
        time,
        show,
        range,
        crate::config::DividerPosition::Before,
        doc_text,
        refresh_keywords,
    )
}

fn show_divider_hour(line: &str) -> Option<u32> {
    show_divider_key(line)?.split('|').next()?.parse().ok()
}

fn section_divider_hour(lines: &[&str], idx: usize, pos: crate::config::DividerPosition) -> Option<u32> {
    match pos {
        crate::config::DividerPosition::Before => lines.get(..idx)?.iter().rev().find_map(|l| show_divider_hour(l)),
        crate::config::DividerPosition::After => lines.get(idx + 1..)?.iter().find_map(|l| show_divider_hour(l)),
    }
}

fn divider_matches_show(div_hour: u32, show: &str, range: Option<&ShowRange>) -> bool {
    if let Some(r) = range {
        return r.covers_divider_hour(div_hour);
    }
    let s = show.trim();
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(h) = s[..2].parse::<u32>() {
            return (div_hour % 24) == (h % 24);
        }
    }
    true
}

struct LineCtx<'a> {
    needle: &'a str,
    entry_time: Option<&'a str>,
    show: &'a str,
    show_min: Option<i64>,
    range: Option<&'a ShowRange>,
    lines: &'a [&'a str],
    line_idx: usize,
    divider_position: crate::config::DividerPosition,
    refresh_keywords: &'a [String],
}

fn match_entry_in_range_with_divider(
    slug: &str,
    time: &str,
    show: &str,
    range: Option<&ShowRange>,
    divider_position: crate::config::DividerPosition,
    doc_text: &str,
    refresh_keywords: &[String],
) -> MatchResult {
    let needle = fold_whitespace(slug);
    if needle.is_empty() {
        return MatchResult::default();
    }
    let entry_time = padded_time(time);
    let show_min = show_minute(show);
    let lines: Vec<&str> = doc_text.lines().collect();
    let mut hay = String::new();
    let hit = (0..lines.len()).rev().find_map(|idx| {
        let ctx = LineCtx {
            needle: &needle,
            entry_time: entry_time.as_deref(),
            show,
            show_min,
            range,
            lines: &lines,
            line_idx: idx,
            divider_position,
            refresh_keywords,
        };
        line_status_buf(lines[idx], &ctx, &mut hay).map(|r| (idx, r))
    });
    let Some((hit_idx, mut result)) = hit else {
        return MatchResult::default();
    };
    if matches!(result.status, MatchStatus::KeepRefresh)
        || (result.same_show_in_doc && matches!(result.status, MatchStatus::InDoc | MatchStatus::Removed))
    {
        let mut count = 0u32;
        for line in &lines[..hit_idx] {
            fold_whitespace_into(line, &mut hay);
            if hay.starts_with('#') {
                continue;
            }
            if let Some(j_idx) = find_slug_in_folded(&hay, &needle) {
                let prefix = strip_tel_marker(&hay[..j_idx]);
                if is_refresh_prefix(prefix.as_str(), refresh_keywords) {
                    count = count.saturating_add(1);
                }
            }
        }
        result.prior_refresh_count = count;
    }
    result
}

/// 節次資料夾名稱（`1800`、`0100`）→ 播出日裡的第幾分鐘；不是四位數字回 None。
fn show_minute(show: &str) -> Option<i64> {
    let s = show.trim();
    if s.len() != 4 || !s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i64 = s.parse().ok()?;
    (n / 100 < 24 && n % 100 < 60).then(|| broadcast_minute(n / 100, n % 100))
}

/// How one doc line reads for the slug `ctx.needle` (already normalized), or None when
/// the slug is not on it.
fn line_status_buf(line: &str, ctx: &LineCtx<'_>, hay: &mut String) -> Option<MatchResult> {
    fold_whitespace_into(line, hay);
    if hay.starts_with('#') {
        return None;
    }
    let idx = find_slug_in_folded(hay, ctx.needle)?;
    let prefix = strip_tel_marker(&hay[..idx]);
    let prefix = prefix.as_str();
    let line_time = time_after(&hay[idx + ctx.needle.len()..]);
    let time_in_show = |lt: Option<&str>| -> bool {
        if let Some(ls) = lt.and_then(clock_secs) {
            if let Some(r) = ctx.range {
                return r.same_show_time(ls, ctx.entry_time.and_then(clock_secs));
            }
            if let Some(dh) = section_divider_hour(ctx.lines, ctx.line_idx, ctx.divider_position) {
                return divider_matches_show(dh, ctx.show, None);
            }
            if let Some(sm) = ctx.show_min {
                let lm = broadcast_minute(ls / 3600, (ls % 3600) / 60);
                return (sm - 30..=sm + 125).contains(&lm);
            }
            return true;
        }
        if let Some(dh) = section_divider_hour(ctx.lines, ctx.line_idx, ctx.divider_position) {
            return divider_matches_show(dh, ctx.show, ctx.range);
        }
        true
    };
    let (status, same_show_in_doc) = if prefix.is_empty() {
        (MatchStatus::InDoc, time_in_show(line_time.as_deref()))
    } else if is_refresh_prefix(prefix, ctx.refresh_keywords) {
        // 標記帶時間（抓18）：rundown 時間未到 18:00 就先當作已在文件；無累積時間看節次。
        let not_yet = match (refresh_marker_minute(prefix), ctx.entry_time, ctx.show_min) {
            (Some(mark), Some(e), _) => {
                let h: i64 = e[0..2].parse().unwrap_or(0);
                let m: i64 = e[3..5].parse().unwrap_or(0);
                broadcast_minute(h, m) < mark
            }
            (Some(mark), None, Some(s)) => s < mark,
            _ => false,
        };
        // 沒帶時間的抓新行：文件時間與 rundown 落在同一節算同一次播出（微調），不重抓。
        let same_airing = |e: &str, l: &str| {
            refresh_marker_minute(prefix).is_none()
                && ctx.range.zip(clock_secs(e)).zip(clock_secs(l)).is_some_and(|((r, e), l)| r.same_airing(e, l))
        };
        match (ctx.entry_time, line_time.as_deref()) {
            (Some(e), Some(l)) if e == l => (MatchStatus::InDoc, time_in_show(Some(l))),
            (Some(e), Some(l)) if same_airing(e, l) => (MatchStatus::InDoc, true),
            // 時間未到的 `(抓18)` 只是等待未來節次的標記，不是本節次已寫入的稿。
            _ if not_yet => (MatchStatus::InDoc, false),
            _ => (MatchStatus::KeepRefresh, false),
        }
    } else {
        (MatchStatus::Removed, is_claim_prefix(prefix) && time_in_show(line_time.as_deref()))
    };
    Some(MatchResult {
        status,
        matched_line: Some(line.trim().to_string()),
        cross_day: false,
        same_show_in_doc,
        prior_refresh_count: 0,
    })
}

/// 比對一則稿件需要的東西。
#[derive(Debug, Clone, Copy)]
pub struct EntryQuery<'a> {
    pub slug: &'a str,
    pub time: &'a str,
    pub title: &'a str,
    /// 這則所在的節次（`1800`），沒有累積時間時判斷 (抓18) 用；不知道給空字串。
    pub show: &'a str,
    /// 這則所在節次的範圍：沒帶時間的抓新行同一節不重抓。不知道給 None。
    pub range: Option<&'a ShowRange>,
    /// 節次分隔線放節前或節後（判斷無時間行屬於哪一節用）。
    pub divider_position: crate::config::DividerPosition,
}

/// 以日期段落為範圍比對一則稿件（沒有日期分隔線退回整份；前一天須標題相同且已處理才算重播）。
pub fn match_in_days(
    q: EntryQuery,
    days: &DaySections,
    whole_doc: &str,
    refresh_keywords: &[String],
    title_strip: Option<&[String]>,
) -> MatchResult {
    if !days.has_dividers {
        return match_entry_in_range_with_divider(
            q.slug,
            q.time,
            q.show,
            q.range,
            q.divider_position,
            whole_doc,
            refresh_keywords,
        );
    }
    let today = match_entry_in_range_with_divider(
        q.slug,
        q.time,
        q.show,
        q.range,
        q.divider_position,
        days.today.as_deref().unwrap_or(""),
        refresh_keywords,
    );
    if today.status == MatchStatus::Removed && is_prelisted(q.slug, today.matched_line.as_deref(), days.today.as_deref()) {
        return MatchResult { status: MatchStatus::PreListed, same_show_in_doc: false, ..today };
    }
    if today.matched_line.is_some() {
        return today;
    }
    let (Some(strip), Some(previous)) = (title_strip, days.previous.as_deref()) else {
        return today;
    };
    let wanted = normalize_title(q.title, strip);
    let needle = fold_whitespace(q.slug);
    if wanted.is_empty() || needle.is_empty() {
        return today;
    }
    let lines: Vec<&str> = previous.lines().collect();
    let entry_time = padded_time(q.time);
    let prev_ctx = LineCtx {
        needle: &needle,
        entry_time: entry_time.as_deref(),
        show: q.show,
        show_min: show_minute(q.show),
        range: None,
        lines: &[],
        line_idx: 0,
        divider_position: q.divider_position,
        refresh_keywords,
    };
    let mut hay = String::new();
    (0..lines.len())
        .rev()
        .find_map(|i| {
            let r = line_status_buf(lines[i], &prev_ctx, &mut hay)?;
            let doc_title = lines[i + 1..].iter().find(|l| !l.trim().is_empty())?;
            (normalize_title(doc_title, strip) == wanted).then_some(r)
        })
        .map(|r| match r.status {
            // 前一天有處理標記（00、UP、(X/…)）＝已上傳過的重播，不寫。
            MatchStatus::Removed => MatchResult { cross_day: true, same_show_in_doc: false, ..r },
            // 前一天沒標記或是 (抓新) 都還沒上，當新稿寫。
            _ => today.clone(),
        })
        .unwrap_or(today)
}
