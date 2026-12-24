use super::strip_tel_marker;
use crate::text_fold::fold_whitespace;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

static SHOW_DIVIDER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^=+\s*(\d{4}|\d{1,2})(?:\s+(.*?))?\s*=*$").unwrap());
static DATE_DIVIDER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^=+[=\s]*(\d{4})\s*(?:=[=\s]*)?$").unwrap());
static HEADER_TIME_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:^|\s)(\d{1,2}):(\d{2}):(\d{2})(?:\s|$)").unwrap());
static BROADCAST_TIME_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:^|\D)(\d{1,2}):(\d{2}):(\d{2})(?:\D|$)").unwrap());

/// 協作文件依日期分隔線切出來的兩段。
#[derive(Debug, Clone, PartialEq)]
pub struct DaySections {
    /// 今天的段落；文件裡還沒有今天的分隔線是 None。
    pub today: Option<String>,
    /// 前一天的段落。
    pub previous: Option<String>,
    /// 文件裡至少有一條日期分隔線。沒有的話只能退回掃整份。
    pub has_dividers: bool,
    /// 照文件裡最後一條日期分隔線的格式，換成今天日期的分隔線。
    pub today_header: Option<String>,
}

pub fn day_sections(doc_text: &str, today: &str, previous: &str) -> DaySections {
    let mut last_divider = None;
    let mut inside_today = false;
    let mut inside_prev = false;
    let mut found_today = false;
    let mut found_prev = false;
    let mut today_lines = Vec::new();
    let mut prev_lines = Vec::new();

    for line in doc_text.lines() {
        if let Some(d) = date_divider(line) {
            last_divider = Some(line);
            inside_today = d == today;
            inside_prev = d == previous;
            found_today |= inside_today;
            found_prev |= inside_prev;
            continue;
        }
        if inside_today {
            today_lines.push(line);
        }
        if inside_prev {
            prev_lines.push(line);
        }
    }

    let today_header = last_divider.map(|line| {
        let line = line.trim();
        let mmdd = date_divider(line).unwrap_or_default();
        // The digits may have been typed fullwidth; replace whichever form is there.
        match line.rfind(&mmdd) {
            Some(i) => format!("{}{}{}", &line[..i], today, &line[i + mmdd.len()..]),
            None => {
                let wide: String = mmdd.chars().map(|c| char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)).collect();
                line.replacen(&wide, today, 1)
            }
        }
    });
    DaySections {
        today: found_today.then(|| today_lines.join("\n")),
        previous: found_prev.then(|| prev_lines.join("\n")),
        has_dividers: last_divider.is_some(),
        today_header,
    }
}

/// 標題比對前的正規化：全形轉半形，去掉工具自己加的前綴／標記、空白與標點，只留文字數字。
pub fn normalize_title(title: &str, strip: &[String]) -> String {
    let mut s = fold_whitespace(title);
    for tag in strip {
        let tag = fold_whitespace(tag);
        if !tag.is_empty() {
            s = s.replace(&tag, "");
        }
    }
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// 節次分隔線：`==== 07 ====`、`==== 22 關鍵時刻 ====`（等號中間是 1～2 位數的小時）。
pub(super) fn is_show_divider(line: &str) -> bool {
    show_divider_key(line).is_some()
}

/// 節次／節目分隔線的身分鍵（`HH|節目名`，區別於日期分隔線）；手打 `===17===` 與 `==== 17 ====` 視為同一條。
pub fn show_divider_key(line: &str) -> Option<String> {
    if date_divider(line).is_some() {
        return None;
    }
    let norm = fold_whitespace(line);
    let c = SHOW_DIVIDER_RE.captures(&norm)?;
    let digits = &c[1];
    let hour: u32 = if digits.len() == 4 { digits[..2].parse().ok()? } else { digits.parse().ok()? };
    if hour > 24 {
        return None;
    }
    let name = c.get(2).map_or("", |m| m.as_str()).trim_matches(|ch: char| ch == '=' || ch.is_whitespace());
    Some(format!("{hour:02}|{name}"))
}

/// 今天段落的預列區（v0.3.23）：日期分隔線之後、第一條節次分隔線之前的行。
pub fn prelist_lines(today_section: &str) -> Vec<&str> {
    today_section.lines().take_while(|l| !is_show_divider(l)).collect()
}

fn has_broadcast_time(after_slug: &str) -> bool {
    BROADCAST_TIME_RE.captures_iter(after_slug).any(|c| {
        let h: u32 = c[1].parse().unwrap_or(99);
        let m: u32 = c[2].parse().unwrap_or(99);
        let s: u32 = c[3].parse().unwrap_or(99);
        h <= 29 && m <= 59 && s <= 59
    })
}

/// `matched_line` 是不是預列區裡、slug 前面剛好是 `(X)` 且無播出時間（`HH:MM:SS`）的那一行。
pub(super) fn is_prelisted(slug: &str, matched_line: Option<&str>, today_section: Option<&str>) -> bool {
    let (Some(line), Some(section)) = (matched_line, today_section) else { return false };
    if !prelist_lines(section).iter().any(|l| l.trim() == line) {
        return false;
    }
    let hay = fold_whitespace(line);
    let needle = fold_whitespace(slug);
    let Some(idx) = super::find_slug_in_folded(&hay, &needle) else { return false };
    if !strip_tel_marker(&hay[..idx]).eq_ignore_ascii_case("(x)") {
        return false;
    }
    !has_broadcast_time(&hay[idx + needle.len()..])
}

/// 今天的段落還不存在或是空的：第一次寫入時可以補預列清單（v0.3.23）。文件裡完全沒有
/// 日期分隔線就不補（沒有段落可言）。
pub fn prelist_wanted(doc_text: &str, today: &str, previous: &str) -> bool {
    let days = day_sections(doc_text, today, previous);
    days.has_dividers && days.today.as_deref().is_none_or(|t| t.trim().is_empty())
}

/// 決策紀錄用：前一天段落裡出現這個 slug 的每一行，和它下面那一行標題（正規化後）。
pub fn previous_day_lines(slug: &str, days: &DaySections, strip: &[String]) -> Vec<(String, String)> {
    let needle = fold_whitespace(slug);
    let Some(previous) = days.previous.as_deref() else { return Vec::new() };
    if needle.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = previous.lines().collect();
    (0..lines.len())
        .filter(|&i| fold_whitespace(lines[i]).contains(&needle))
        .map(|i| {
            let title = lines[i + 1..].iter().find(|l| !l.trim().is_empty()).map(|t| normalize_title(t, strip));
            (lines[i].trim().to_string(), title.unwrap_or_default())
        })
        .collect()
}

/// Whether a line is a date divider (`========1017========`), returning its MMDD.
/// Distinguishes MMDD (month 01-12, day 01-31) from time-slot dividers (`HH00`).
pub(super) fn date_divider(line: &str) -> Option<String> {
    let norm = fold_whitespace(line);
    let mmdd = DATE_DIVIDER_RE.captures(&norm)?[1].to_string();
    let (mm, dd): (u32, u32) = (mmdd[..2].parse().ok()?, mmdd[2..].parse().ok()?);
    ((1..=12).contains(&mm) && (1..=31).contains(&dd)).then_some(mmdd)
}

/// Scan lines under `mmdd` date divider(s), passing `(line_idx, line, in_prelist)` to `on_line`.
pub(super) fn scan_date_section<'a>(doc_text: &'a str, mmdd: &str, mut on_line: impl FnMut(usize, &'a str, bool)) -> bool {
    let mut found = false;
    let mut inside = false;
    let mut seen_show = false;
    for (n, line) in doc_text.lines().enumerate() {
        if let Some(d) = date_divider(line) {
            inside = d == mmdd;
            found |= inside;
            if inside {
                seen_show = false;
            }
            continue;
        }
        if inside {
            if is_show_divider(line) {
                seen_show = true;
            }
            on_line(n, line, !seen_show);
        }
    }
    found
}

/// The lines under the `mmdd` date divider(s), or `None` when no such divider exists.
pub fn date_section(doc_text: &str, mmdd: &str) -> Option<String> {
    let mut out = Vec::new();
    let found = scan_date_section(doc_text, mmdd, |_, line, _| out.push(line));
    found.then(|| out.join("\n"))
}

/// 協作文件單日段落裡抽取的「標頭行 → 最新標題」紀錄（供剪輯工具同步人工修改後的檔名）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocTitleEntry {
    pub header: String,
    pub title: String,
    #[serde(default)]
    pub show_hour: String,
    #[serde(default)]
    pub changed_at: i64,
}

fn is_header_line(line: &str) -> bool {
    if date_divider(line).is_some() || is_show_divider(line) {
        return false;
    }
    let norm = fold_whitespace(line);
    HEADER_TIME_RE.captures(&norm).is_some_and(|c| {
        let h: u32 = c[1].parse().unwrap_or(99);
        let m: u32 = c[2].parse().unwrap_or(99);
        let s: u32 = c[3].parse().unwrap_or(99);
        h <= 29 && m <= 59 && s <= 59
    })
}

fn is_plausible_title(line: &str) -> bool {
    let t = line.trim();
    let chars = t.chars().count();
    if !(4..=120).contains(&chars) {
        return false;
    }
    if date_divider(t).is_some() || is_show_divider(t) || is_header_line(t) {
        return false;
    }
    // 關鍵字行通常以「、」串接 4 個以上詞組，避免標題被刪空時誤抓關鍵字行。
    t.matches('、').count() < 4
}

/// 從協作文件單日段落抽取所有稿件的 `(標頭行, 最新標題, 節次小時)`。
pub fn extract_doc_titles(section: &str) -> Vec<DocTitleEntry> {
    let lines: Vec<&str> = section.lines().collect();
    let mut out = Vec::new();
    let mut cur_show_hour = String::new();
    for (i, &line) in lines.iter().enumerate() {
        if let Some(key) = show_divider_key(line) {
            if let Some(h) = key.split('|').next() {
                cur_show_hour = h.to_string();
            }
            continue;
        }
        if !is_header_line(line) {
            continue;
        }
        let mut title = None;
        for &cand in lines.iter().skip(i + 1).take(2) {
            let trimmed = cand.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_plausible_title(trimmed) {
                title = Some(trimmed.to_string());
            }
            break;
        }
        if let Some(title) = title {
            out.push(DocTitleEntry {
                header: line.trim().to_string(),
                title,
                show_hour: cur_show_hour.clone(),
                changed_at: 0,
            });
        }
    }
    out
}

/// 合併新舊標題清單：同一節次相同標題沿用先前 `changed_at`，新標題或改過字的標記為 `now_ts`。
pub fn merge_doc_titles(prev: &[DocTitleEntry], fresh: Vec<DocTitleEntry>, now_ts: i64) -> Vec<DocTitleEntry> {
    fresh
        .into_iter()
        .map(|mut e| {
            let keep = prev
                .iter()
                .rev()
                .find(|p| p.show_hour == e.show_hour && p.title == e.title)
                .map(|p| p.changed_at)
                .filter(|&ts| ts > 0);
            e.changed_at = keep.unwrap_or(now_ts);
            e
        })
        .collect()
}
