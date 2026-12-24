use super::sections::scan_date_section;
use super::{clock_secs, is_refresh_prefix};
use crate::text_fold::{fold_char, fold_whitespace};

/// rundown 裡一列已播出的稿，和它所屬節次的範圍（`inews::Window`，秒，節次時間軸）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeRow {
    pub show: String,
    pub slug: String,
    /// rundown 的時間 `HH:MM:SS`（工具寫進文件的那個累積時間）。
    pub time: String,
    /// 節次整點（當天第幾秒），把時間拉到同一條時間軸用。
    pub nominal: u32,
    pub start: i64,
    pub end: i64,
}

/// 要改的一行。`line` 是整份文件的第幾行（0 起算），`offset` 是時間在那一行裡的 UTF-16 位置。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeCorrection {
    pub show: String,
    pub slug: String,
    pub line: usize,
    pub line_text: String,
    pub offset: usize,
    pub old_time: String,
    pub new_time: String,
    /// 這一行是同一節同一個 slug 的第幾個（依時間先後），連續幾輪是否一樣用。
    pub ordinal: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimePlan {
    pub corrections: Vec<TimeCorrection>,
    /// `[校正略過]` 的內容（`slug：原因`）。
    pub skips: Vec<String>,
}

/// 一行裡時間字串的位置（字元 index）和秒數。
struct TimeSpot {
    start: usize,
    len: usize,
    secs: i64,
}

/// `from` 之後第一個時間：`18:05:52`、`18：05：52`、`180552`；前後不能緊接數字。
fn find_time(chars: &[char], from: usize) -> Option<TimeSpot> {
    let digit = |i: usize| chars.get(i).is_some_and(|c| c.is_ascii_digit());
    let num = |a: usize, b: usize| -> i64 {
        chars[a..b].iter().fold(0, |n, c| n * 10 + c.to_digit(10).unwrap_or(0) as i64)
    };
    let valid = |h: i64, m: i64, s: i64| h < 30 && m < 60 && s < 60;
    let mut i = from;
    while i < chars.len() {
        if !digit(i) || (i > 0 && digit(i - 1)) {
            i += 1;
            continue;
        }
        let mut run = i;
        while digit(run) {
            run += 1;
        }
        let n = run - i;
        // HH:MM:SS（時可以是 1 位數）
        if (n == 1 || n == 2)
            && chars.get(run) == Some(&':')
            && digit(run + 1) && digit(run + 2) && !digit(run + 3)
            && chars.get(run + 3) == Some(&':')
            && digit(run + 4) && digit(run + 5) && !digit(run + 6)
        {
            let (h, m, s) = (num(i, run), num(run + 1, run + 3), num(run + 4, run + 6));
            if valid(h, m, s) {
                return Some(TimeSpot { start: i, len: run + 6 - i, secs: h * 3600 + m * 60 + s });
            }
        }
        if n == 6 {
            let (h, m, s) = (num(i, i + 2), num(i + 2, i + 4), num(i + 4, i + 6));
            if valid(h, m, s) {
                return Some(TimeSpot { start: i, len: 6, secs: h * 3600 + m * 60 + s });
            }
        }
        i = run;
    }
    None
}

/// slug 在這一行（已折半形）的結束位置；後面緊接英數字或 `-` 視為不同 slug（`甲1800-1`）。
fn slug_end(folded: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || folded.len() < needle.len() {
        return None;
    }
    (0..=folded.len() - needle.len()).find_map(|i| {
        let end = i + needle.len();
        let boundary = folded.get(end).is_none_or(|c| !(c.is_alphanumeric() || *c == '-'));
        (folded[i..end] == *needle && boundary).then_some(end)
    })
}

/// 照舊時間的寫法寫新時間：分隔符號、全形半形、時是不是 1 位數都照舊。
fn restyle_time(old: &[char], new_secs: i64) -> String {
    let s = new_secs.rem_euclid(86_400);
    let digits = format!("{:02}{:02}{:02}", s / 3600, (s / 60) % 60, s % 60);
    let old_digits = old.iter().filter(|c| fold_char(**c).is_ascii_digit()).count();
    let mut new: Vec<char> = digits.chars().collect();
    if old_digits == 5 && new[0] == '0' {
        new.remove(0);
    }
    let wide = old.iter().any(|c| ('０'..='９').contains(c));
    let put = |c: char| if wide { char::from_u32(c as u32 + 0xFEE0).unwrap_or(c) } else { c };
    let mut out = String::new();
    let mut it = new.into_iter();
    if old_digits == 5 && digits.len() - old_digits == 1 && !digits.starts_with('0') {
        // 9:05:00 → 10:01:00：多出來的那位數放最前面。
        out.push(put(it.next().unwrap_or('0')));
    }
    for c in old {
        if fold_char(*c).is_ascii_digit() {
            out.push(put(it.next().unwrap_or('0')));
        } else {
            out.push(*c);
        }
    }
    out
}

struct Candidate<'a> {
    line: usize,
    text: &'a str,
    spot: TimeSpot,
}

/// 依今天段落和 rundown 已播出的列算出時間校正計畫（只改今天範圍內且非抓新、時間差未超上限的列）。
pub fn plan_time_corrections(
    doc_text: &str,
    today: &str,
    rows: &[TimeRow],
    refresh_keywords: &[String],
    max_delta_minutes: u32,
) -> TimePlan {
    let mut plan = TimePlan::default();
    let mut lines: Vec<(usize, &str, bool)> = Vec::new();
    if !scan_date_section(doc_text, today, |n, line, in_prelist| lines.push((n, line, in_prelist))) {
        return plan;
    }

    // (節次, slug) 依 rundown 順序分組。
    let mut groups: Vec<(&str, &str, Vec<&TimeRow>)> = Vec::new();
    for r in rows {
        match groups.iter_mut().find(|(show, slug, _)| *show == r.show && *slug == r.slug) {
            Some(g) => g.2.push(r),
            None => groups.push((&r.show, &r.slug, vec![r])),
        }
    }

    for (show, slug, group) in groups {
        let needle: Vec<char> = fold_whitespace(slug).chars().collect();
        if needle.is_empty() {
            continue;
        }
        let first = group[0];
        let axis = |t: i64| crate::inews::unwrap_near(t, first.nominal as i64);
        let in_range = |t: i64| (first.start..first.end).contains(&axis(t));

        let mut candidates = Vec::new();
        let mut refresh_lines = 0;
        let mut out_of_range = Vec::new();
        let mut untimed = false;
        for &(n, text, in_prelist) in &lines {
            let folded: Vec<char> = text.chars().map(fold_char).collect();
            if folded.iter().find(|c| !c.is_whitespace()) == Some(&'#') {
                continue;
            }
            let Some(end) = slug_end(&folded, &needle) else { continue };
            let start = end - needle.len();
            let prefix: String = folded[..start].iter().collect();
            let norm_prefix = fold_whitespace(&prefix);
            if is_refresh_prefix(&norm_prefix, refresh_keywords) {
                refresh_lines += 1;
                continue;
            }
            match find_time(&folded, end) {
                Some(spot) if in_range(spot.secs) => candidates.push(Candidate { line: n, text, spot }),
                Some(spot) => out_of_range.push(crate::inews::format_clock(spot.secs)),
                None if in_prelist && norm_prefix.eq_ignore_ascii_case("(x)") => {
                    // 今天段落最上方的無時間 `(X)` 預列行不算缺少時間，不阻擋下方播出行的時間校正。
                    continue;
                }
                None => untimed = true,
            }
        }
        if refresh_lines > 0 && candidates.is_empty() {
            plan.skips.push(format!("{slug}：{show} 只有抓新行，不改（抓新要用它的時間判斷）"));
        }
        if !out_of_range.is_empty() && candidates.is_empty() {
            plan.skips.push(format!("{slug}：文件的 {} 在 {show} 節次範圍外，視為其他節次的播出紀錄", out_of_range.join("、")));
        }
        if untimed {
            plan.skips.push(format!("{slug}：今天段落有一行找不到時間，這一輪不改"));
            continue;
        }
        if candidates.is_empty() {
            continue;
        }
        if candidates.len() != group.len() {
            plan.skips.push(format!(
                "{slug}：{show} rundown 有 {} 列、文件範圍內有 {} 行，無法配對",
                group.len(),
                candidates.len()
            ));
            continue;
        }
        let mut times = Vec::with_capacity(group.len());
        for r in &group {
            match clock_secs(&r.time) {
                Some(t) => times.push(axis(t)),
                None => {
                    plan.skips.push(format!("{slug}：rundown 時間「{}」無法解析", r.time));
                    times.clear();
                    break;
                }
            }
        }
        if times.len() != group.len() {
            continue;
        }
        times.sort();
        candidates.sort_by_key(|c| axis(c.spot.secs));

        for (ordinal, (c, new_secs)) in candidates.iter().zip(times).enumerate() {
            let delta = (new_secs - axis(c.spot.secs)).abs();
            if delta == 0 {
                continue;
            }
            if delta > max_delta_minutes as i64 * 60 {
                plan.skips.push(format!(
                    "{slug}：{} → {} 差 {} 分鐘，超過上限 {max_delta_minutes} 分鐘，疑似挪稿重播，不改",
                    crate::inews::format_clock(c.spot.secs),
                    crate::inews::format_clock(new_secs),
                    (delta + 59) / 60
                ));
                continue;
            }
            let chars: Vec<char> = c.text.chars().collect();
            let old: &[char] = &chars[c.spot.start..c.spot.start + c.spot.len];
            plan.corrections.push(TimeCorrection {
                show: show.to_string(),
                slug: slug.to_string(),
                line: c.line,
                line_text: c.text.to_string(),
                offset: chars[..c.spot.start].iter().map(|ch| ch.len_utf16()).sum(),
                old_time: old.iter().collect(),
                new_time: restyle_time(old, new_secs),
                ordinal,
            });
        }
    }
    plan
}

/// 連續幾輪的紀錄：`節次|slug|第幾個|舊時間` → (上一輪提出的新時間, 連續幾輪)。
pub type TimeStreaks = std::collections::HashMap<String, (String, u32)>;

pub fn streak_key(c: &TimeCorrection) -> String {
    format!("{}|{}|{}|{}", c.show, c.slug, c.ordinal, c.old_time)
}

/// 同一行、同一個新時間連續 `need` 輪都提出才改，回傳 `(ready, waiting)`。
pub fn stable_corrections(streaks: &mut TimeStreaks, corrections: &[TimeCorrection], need: u32) -> (Vec<TimeCorrection>, usize) {
    let mut next = TimeStreaks::new();
    let mut ready = Vec::new();
    let mut waiting = 0;
    for c in corrections {
        let key = streak_key(c);
        let rounds = match streaks.get(&key) {
            Some((t, n)) if *t == c.new_time => n + 1,
            _ => 1,
        };
        if rounds >= need.max(1) {
            ready.push(c.clone());
        } else {
            waiting += 1;
        }
        next.insert(key, (c.new_time.clone(), rounds));
    }
    *streaks = next;
    (ready, waiting)
}
