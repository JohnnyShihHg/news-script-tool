/// Status of one iNews slug against the work-doc text, per spec §6.
#[derive(Debug, Clone, PartialEq)]
pub enum MatchStatus {
    /// Not found in the doc at all — today's news to cut.
    ToCut,
    /// Found with nothing but whitespace before it (a line this tool wrote, or one a
    /// person added by hand), or a `(抓新)` line for the same 累積時間 — already in the
    /// doc, never written again.
    ///
    /// Used to be folded into ToCut with `matched_line` set, which left every caller
    /// one forgotten check away from writing a hand-added story a second time.
    InDoc,
    /// Found with a prefix containing a refresh keyword (e.g. "抓新") — already
    /// uploaded once but flagged to re-paste.
    KeepRefresh,
    /// Found with some other non-empty prefix before it — already handled, drop it.
    Removed,
    /// 今天段落最前面的預列區（日期分隔線到第一條節次分隔線之間）裡，slug 前面是 `(X)`
    /// 的稿（v0.3.23）：早班不上網的稿先列在這裡。播出時照常完整寫入一次，寫的時候 slug
    /// 前面加 `(X)`；寫過之後最後一行就是那行有時間的 `(X)`，自然變成 `Removed`。
    PreListed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchResult {
    pub status: MatchStatus,
    /// The doc line that matched, if any (for the user to double-check the call).
    pub matched_line: Option<String>,
    /// The match came from the previous day's section (same slug and same title): a
    /// re-run of yesterday's story, not a new one.
    pub cross_day: bool,
    /// `status == InDoc` 且協作文件裡命中的那一行確實屬於「本節次」的寫入紀錄（而非較早節次
    /// 遺留的舊紀錄，也不是 `(抓18)` 這類時間未到的抓新指令）。供 `[別台寫入]` 判斷使用，
    /// 避免把較早節次已經寫過的重播稿誤當成這一節的新寫入送去剪輯。
    pub same_show_in_doc: bool,
}

impl MatchResult {
    fn miss() -> Self {
        MatchResult { status: MatchStatus::ToCut, matched_line: None, cross_day: false, same_show_in_doc: false }
    }
}

/// 一節的範圍，判斷沒帶時間的抓新行是不是「同一次播出」用（v0.3.31）。
///
/// 11/16 `拒外食狂嗆1200`：工具寫了 12:13:00，同事在那行前面加 `(抓新)`，製作人之後把
/// rundown 時間改成 12:12:19 —— 原本時間不完全相同就重抓，同一次播出又寫了一行。現在
/// 文件那行的時間跟 rundown 時間落在同一節就算已在文件。
///
/// 節次照換節的時間（硬時間）切；合併時段（1300 併入 1200，11:40～13:55）裡面再看
/// 小時切開：合併播出時 SOT 可能 12 點播一次、13 點又播一次，13 點那次要重抓。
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


/// Fold fullwidth ASCII (｜FF01–FF5E) and the fullwidth space (U+3000) down to their
/// halfwidth equivalents, and collapse/trim whitespace, so slug text copied from
/// iNews compares equal to the same text as typed/pasted in the work doc.
fn normalize_for_match(s: &str) -> String {
    let folded: String = s
        .chars()
        .map(|c| {
            let code = c as u32;
            if (0xFF01..=0xFF5E).contains(&code) {
                char::from_u32(code - 0xFEE0).unwrap_or(c)
            } else if code == 0x3000 {
                ' '
            } else {
                c
            }
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `HH:MM:SS` zero-padded to 8 chars, or None if `s` is not a time.
fn padded_time(s: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"^\d{1,2}:\d{2}:\d{2}$").unwrap());
    let s = s.trim();
    RE.is_match(s).then(|| format!("{s:0>8}"))
}

/// The first `HH:MM:SS` on a doc line after the slug -- the 累積時間 this tool writes
/// into its header line, which producers copy along when they tag it `(抓新)`.
fn time_after(hay: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\d{1,2}:\d{2}:\d{2}").unwrap());
    RE.find(hay).and_then(|m| padded_time(m.as_str()))
}

/// Classify one slug against the work-doc text, ignoring time. See `match_entry`.
pub fn match_slug(slug: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry(slug, "", doc_text, refresh_keywords)
}

/// Classify one entry (slug + 累積時間) against the work-doc text (one entry per line,
/// as pasted or scraped verbatim). See spec §6 for the "prefix before the slug" rule.
///
/// Takes the **last** matching line, not the first. The same slug legitimately
/// appears more than once across a shift: a producer's original `(抓新) slug` request
/// line, followed later by the plain `slug` line this tool itself writes back. Taking
/// the first line would keep reading the original `(抓新)` request forever and write
/// the same story back on every re-run, even after it was already handled. The last
/// line is whatever is currently true about the story -- if someone adds a fresh
/// `(抓新) slug` line below the plain one later, that also correctly asks for a
/// re-paste again.
///
/// A `(抓新)` line carrying the same time as the entry is the version already in
/// the doc, not a new one: it reads as already there. Without this, a stale scrape
/// (the written-back line not in it yet) kept asking for the same version again --
/// a re-grab only makes sense once iNews has a different 累積時間. Lines or entries
/// without a time fall back to the slug-only rule.
pub fn match_entry(slug: &str, time: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry_in_show(slug, time, "", doc_text, refresh_keywords)
}

/// `match_entry`，另外帶這則所在的節次（`1800`）：卡片沒有累積時間時，`(抓18)` 改看
/// 節次有沒有到 1800（v0.3.20）。
pub fn match_entry_in_show(slug: &str, time: &str, show: &str, doc_text: &str, refresh_keywords: &[String]) -> MatchResult {
    match_entry_in_range(slug, time, show, None, doc_text, refresh_keywords)
}

/// `match_entry_in_show`，另外帶這則所在節次的範圍（v0.3.31）：沒帶時間的抓新行，時間跟
/// rundown 落在同一節（合併時段再看小時）就算已在文件。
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
        crate::config::DividerPosition::Before => lines[..idx].iter().rev().find_map(|l| show_divider_hour(l)),
        crate::config::DividerPosition::After => lines[idx + 1..].iter().find_map(|l| show_divider_hour(l)),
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
    div_hour: Option<u32>,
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
    let needle = normalize_for_match(slug);
    if needle.is_empty() {
        return MatchResult::miss();
    }
    let entry_time = padded_time(time);
    let show_min = show_minute(show);
    let lines: Vec<&str> = doc_text.lines().collect();
    (0..lines.len())
        .rev()
        .find_map(|idx| {
            let ctx = LineCtx {
                needle: &needle,
                entry_time: entry_time.as_deref(),
                show,
                show_min,
                range,
                div_hour: section_divider_hour(&lines, idx, divider_position),
                refresh_keywords,
            };
            line_status(lines[idx], &ctx)
        })
        .unwrap_or_else(MatchResult::miss)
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

/// Whether the text before a slug marks it for a re-grab: one of the refresh
/// keywords (抓新), or a bracket holding a 1-2 digit number -- `(19)slug1800` reads
/// 「抓 19」, the version after the 19:00 show, and counts the same as (抓新); so do
/// `(25)` and `(X/19)` (v0.3.7, user's call). A 4-digit `(2100)` does not, and bare
/// codes such as `00` / `03` outside brackets still mean "handled".
fn is_refresh_prefix(prefix: &str, refresh_keywords: &[String]) -> bool {
    static BRACKET: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\(([^()]*)\)").unwrap());
    static SHORT_NUMBER: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"(^|\D)\d{1,2}(\D|$)").unwrap());
    // 英文關鍵字（BS）大小寫不分：手打的 (bs) 也算。
    let lower = prefix.to_lowercase();
    refresh_keywords.iter().any(|k| {
        let k = normalize_for_match(k).to_lowercase();
        !k.is_empty() && lower.contains(k.as_str())
    }) || BRACKET.captures_iter(prefix).any(|c| SHORT_NUMBER.is_match(&c[1]))
}

/// 時間換成「播出日裡的第幾分鐘」：02:00 是一天的開始（0100 那節收棚，留到 02:00 是
/// 給延棚用的），所以 00:30 排在 23:00 後面。`25` 點＝隔天 01:00 也照算。
fn broadcast_minute(hour: i64, minute: i64) -> i64 {
    (hour * 60 + minute - 120).rem_euclid(24 * 60)
}

/// 抓新標記帶的時間（v0.3.20）：`(抓18)`、`抓 18後`、`抓新 20後`、`(抓1830)`、不寫抓的
/// `(19)`／`(X/19)`／`(25)`。回傳播出日裡的第幾分鐘；沒有時間（`(抓新)`、`(BS)`）回 None。
///
/// 1～2 位數是整點（25＝隔天 01:00），3～4 位數是 HHMM（`抓1830`＝18:30）。不寫「抓」的
/// 只認括號裡 1～2 位數 —— `(2100)` 本來就不是抓新標記，這裡不改。
fn refresh_marker_minute(prefix: &str) -> Option<i64> {
    static GRAB: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"抓\s*新?\s*(\d{1,4})(?:\D|$)").unwrap());
    static BRACKET: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\(([^()]*)\)").unwrap());
    static SHORT_NUMBER: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?:^|\D)(\d{1,2})(?:\D|$)").unwrap());
    let digits = GRAB.captures(prefix).map(|c| c[1].to_string()).or_else(|| {
        BRACKET
            .captures_iter(prefix)
            .find_map(|b| SHORT_NUMBER.captures(&b[1]).map(|c| c[1].to_string()))
    })?;
    let n: i64 = digits.parse().ok()?;
    let (hour, minute) = if digits.len() <= 2 { (n, 0) } else { (n / 100, n % 100) };
    (hour <= 30 && minute < 60).then(|| broadcast_minute(hour, minute))
}

/// How one doc line reads for the slug `ctx.needle` (already normalized), or None when
/// the slug is not on it.
fn line_status(line: &str, ctx: &LineCtx<'_>) -> Option<MatchResult> {
    let hay = normalize_for_match(line);
    let idx = hay.find(ctx.needle)?;
    let prefix = strip_tel_marker(&hay[..idx]);
    let prefix = prefix.as_str();
    let line_time = time_after(&hay[idx + ctx.needle.len()..]);
    let time_in_show = |lt: Option<&str>| -> bool {
        if let Some(ls) = lt.and_then(clock_secs) {
            if let Some(r) = ctx.range {
                return r.same_show_time(ls, ctx.entry_time.and_then(clock_secs));
            }
            if let Some(dh) = ctx.div_hour {
                return divider_matches_show(dh, ctx.show, None);
            }
            if let Some(sm) = ctx.show_min {
                let lm = broadcast_minute(ls / 3600, (ls % 3600) / 60);
                return (sm - 30..=sm + 125).contains(&lm);
            }
            return true;
        }
        if let Some(dh) = ctx.div_hour {
            return divider_matches_show(dh, ctx.show, ctx.range);
        }
        true
    };
    let (status, same_show_in_doc) = if prefix.is_empty() {
        (MatchStatus::InDoc, time_in_show(line_time.as_deref()))
    } else if is_refresh_prefix(prefix, ctx.refresh_keywords) {
        // 標記帶時間（抓18）：這則在 rundown 上的時間還沒到 18:00，就先當作已在文件、
        // 等它排進 1800 以後的節次再抓（v0.3.20）。卡片沒有累積時間（手動載入）就看它
        // 所在的節次；連節次都不知道才照舊直接抓。
        let not_yet = match (refresh_marker_minute(prefix), ctx.entry_time, ctx.show_min) {
            (Some(mark), Some(e), _) => {
                let h: i64 = e[0..2].parse().unwrap_or(0);
                let m: i64 = e[3..5].parse().unwrap_or(0);
                broadcast_minute(h, m) < mark
            }
            (Some(mark), None, Some(s)) => s < mark,
            _ => false,
        };
        // 沒帶時間的抓新行：文件那行的時間跟 rundown 落在同一節，是同一次播出被製作人
        // 微調了時間，不是又播了一次（v0.3.31）。帶時間的照上面「時間到了沒」判斷。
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
        (MatchStatus::Removed, false)
    };
    Some(MatchResult { status, matched_line: Some(line.trim().to_string()), cross_day: false, same_show_in_doc })
}

/// 工具自己寫在電連類 slug 前面的 `(TEL)`（12/08 新規劃）不算「前面有標記」：
/// `(TEL)slug` 跟沒加標記一樣是已在文件，`(TEL)(抓新)slug` 照樣是抓新。不拿掉的話，工具
/// 自己寫的電連行下一輪都會變成「已剔除」，新版本、抓新、時間校正都跟以前不一樣。
/// 只影響每天的比對；晚報照舊把括號標記當沒上網（使用者決定）。
fn strip_tel_marker(prefix: &str) -> String {
    static RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"(?i)\(\s*TEL\s*\)").unwrap());
    RE.replace_all(prefix, "").trim().to_string()
}

/// Classify every (slug, 累積時間) entry against the work-doc text in one pass.
pub fn match_all<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    doc_text: &str,
    refresh_keywords: &[String],
) -> Vec<(&'a str, MatchResult)> {
    entries
        .into_iter()
        .map(|(slug, time)| (slug, match_entry(slug, time, doc_text, refresh_keywords)))
        .collect()
}

// --- 只比對今天的段落（v0.3.2） ---------------------------------------------------
//
// 協作文件通常同時留著今天和前一天的內容，slug 又會跨天重複使用（每天都有
// `季瑩氣象2100`），掃整份會把今天的新稿當成「已上傳」。所以今天的段落照原本的規則
// 比對；前一天的段落只有 slug 和標題都相同才算重複（真的重播）。

/// 協作文件依日期分隔線切出來的兩段。
#[derive(Debug, Clone, PartialEq)]
pub struct DaySections {
    /// 今天的段落；文件裡還沒有今天的分隔線是 None。
    pub today: Option<String>,
    /// 前一天的段落。
    pub previous: Option<String>,
    /// 文件裡至少有一條日期分隔線。沒有的話只能退回掃整份。
    pub has_dividers: bool,
    /// 照文件裡最後一條日期分隔線的格式，換成今天日期的分隔線（今天的段落不存在時
    /// 寫入前補上）。
    pub today_header: Option<String>,
}

pub fn day_sections(doc_text: &str, today: &str, previous: &str) -> DaySections {
    let last_divider = doc_text.lines().rev().find(|l| date_divider(l).is_some());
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
        today: date_section(doc_text, today),
        previous: date_section(doc_text, previous),
        has_dividers: last_divider.is_some(),
        today_header,
    }
}

/// 標題比對前的正規化：全形轉半形，去掉工具自己加的前綴（`最新》`、`獨家》`）和標記
/// （`(勿上網)` 等），再去掉所有空白和標點符號。只留文字和數字，完全相同才算同一則。
pub fn normalize_title(title: &str, strip: &[String]) -> String {
    let mut s = normalize_for_match(title);
    for tag in strip {
        let tag = normalize_for_match(tag);
        if !tag.is_empty() {
            s = s.replace(&tag, "");
        }
    }
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// 比對一則稿件需要的東西。
#[derive(Debug, Clone, Copy)]
pub struct EntryQuery<'a> {
    pub slug: &'a str,
    pub time: &'a str,
    pub title: &'a str,
    /// 這則所在的節次（`1800`），沒有累積時間時判斷 (抓18) 用；不知道給空字串。
    pub show: &'a str,
    /// 這則所在節次的範圍（v0.3.31）：沒帶時間的抓新行同一節不重抓。不知道給 None。
    pub range: Option<&'a ShowRange>,
    /// 節次分隔線放節前或節後（判斷無時間行屬於哪一節用）。
    pub divider_position: crate::config::DividerPosition,
}

/// 以日期段落為範圍比對一則稿件。
///
/// - 文件沒有任何日期分隔線：退回掃整份（呼叫端要提醒使用者）。
/// - 今天的段落有這個 slug：照 `match_entry` 的規則（同一天重播 = 已上傳）。
/// - 今天沒有、前一天有：`title_strip` 是 Some（有開跨天標題比對）而且兩邊都抓得到
///   標題、正規化後相同，而且前一天那一行 slug 前面有處理標記，才算已上傳的重播
///   （`Removed` + `cross_day`）；前一天沒標記或是 (抓新) 都還沒上，跟新稿一樣要寫。
///   標題取那一行下面第一個非空白行 —— 這個工具寫進文件的第二行就是標題。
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
    let needle = normalize_for_match(q.slug);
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
        div_hour: None,
        refresh_keywords,
    };
    (0..lines.len())
        .rev()
        .find_map(|i| {
            let r = line_status(lines[i], &prev_ctx)?;
            let doc_title = lines[i + 1..].iter().find(|l| !l.trim().is_empty())?;
            (normalize_title(doc_title, strip) == wanted).then_some(r)
        })
        .map(|r| match r.status {
            // 前一天有處理標記（00、UP、(X/…)）＝已上傳過的重播，不寫。
            MatchStatus::Removed => MatchResult { cross_day: true, same_show_in_doc: false, ..r },
            // 前一天 slug 前面沒標記＝還沒處理；(抓新) 的隔天沒上也要重抓。都當新稿寫（v0.3.5）。
            _ => today.clone(),
        })
        .unwrap_or(today)
}

/// 節次分隔線：`==== 07 ====`、`==== 22 關鍵時刻 ====`（等號中間是 1～2 位數的小時）。
fn is_show_divider(line: &str) -> bool {
    show_divider_key(line).is_some()
}

/// 節次／節目分隔線的「身分」：小時＋節目名稱（v0.3.28）。寫法不同但指同一節的都算同一條：
/// 工具寫的 `==== 17 ====`、同事手打的 `===17===`、`=======0900`、`======1500`、全形等號。
/// 節目分隔線 `==== 22 關鍵時刻 ====` 和 `===22===` 不同（名稱不同）。日期分隔線不算。
///
/// 11/15 17:48 App 重開後補 1700 收尾，文件裡的 17 是同事手打的 `===17===`，以前只認一模
/// 一樣的一行，於是又寫了一條 `==== 17 ====`。
pub fn show_divider_key(line: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^=+\s*(\d{4}|\d{1,2})(?:\s+(.*?))?\s*=*$").unwrap()
    });
    if date_divider(line).is_some() {
        return None;
    }
    let norm = normalize_for_match(line);
    let c = RE.captures(&norm)?;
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

/// `matched_line` 是不是預列區裡、slug 前面剛好是 `(X)` 的那一行。
fn is_prelisted(slug: &str, matched_line: Option<&str>, today_section: Option<&str>) -> bool {
    let (Some(line), Some(section)) = (matched_line, today_section) else { return false };
    if !prelist_lines(section).iter().any(|l| l.trim() == line) {
        return false;
    }
    let hay = normalize_for_match(line);
    let needle = normalize_for_match(slug);
    let Some(idx) = hay.find(&needle) else { return false };
    strip_tel_marker(&hay[..idx]).eq_ignore_ascii_case("(x)")
}

/// 今天的段落還不存在或是空的：第一次寫入時可以補預列清單（v0.3.23）。文件裡完全沒有
/// 日期分隔線就不補（沒有段落可言）。
pub fn prelist_wanted(doc_text: &str, today: &str, previous: &str) -> bool {
    let days = day_sections(doc_text, today, previous);
    days.has_dividers && days.today.as_deref().is_none_or(|t| t.trim().is_empty())
}

/// 決策紀錄用：前一天段落裡出現這個 slug 的每一行，和它下面那一行標題（正規化後）。
pub fn previous_day_lines(slug: &str, days: &DaySections, strip: &[String]) -> Vec<(String, String)> {
    let needle = normalize_for_match(slug);
    let Some(previous) = days.previous.as_deref() else { return Vec::new() };
    if needle.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = previous.lines().collect();
    (0..lines.len())
        .filter(|&i| normalize_for_match(lines[i]).contains(&needle))
        .map(|i| {
            let title = lines[i + 1..].iter().find(|l| !l.trim().is_empty()).map(|t| normalize_title(t, strip));
            (lines[i].trim().to_string(), title.unwrap_or_default())
        })
        .collect()
}

// --- 晚報 (evening bulletin) ---------------------------------------------------
//
// The evening list asks the opposite question from the everyday compare. There, a
// slug *missing* from the doc is news to cut; here, only a story that is in the doc
// under the chosen day *and* went online counts, so "not found" is a miss.
//
// A prefix alone does not keep a story off. The 1800 bulletin re-runs (possibly
// revised) 1200 stories whose doc lines already carry an "uploaded" prefix such as
// YH / 00 / UP, and those must stay selectable. Only a bracketed tag in front of the
// slug -- (YT), (勿上網), (x/threads)... the tags that mean it never went online,
// exactly as in the everyday compare -- or one of the configured markers (抓新)
// keeps it off.

/// Whether a line is a date divider (`========1017========`), returning its MMDD.
///
/// Date dividers carry `=` on both sides, but so do some hand-typed time-slot
/// dividers (`====0900====`), so the `=` alone cannot tell them apart. What does:
/// slots only ever mark the hour (`HH00`: 0900, 1800, 2400, 0000), while a date is
/// a real MMDD (1028, 1030) -- month 01-12, day 01-31, so never `..00` (v0.3.6).
/// The real doc mixes spaces, tabs and fullwidth `＝`, so the line is normalized first.
fn date_divider(line: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"^=+[=\s]*(\d{4})\s*(?:=[=\s]*)?$").unwrap());
    let norm = normalize_for_match(line);
    let mmdd = RE.captures(&norm)?[1].to_string();
    // 節次分隔線只標整點（0900、1800、2400），日期是 MMDD（1028、1030）。
    let (mm, dd): (u32, u32) = (mmdd[..2].parse().ok()?, mmdd[2..].parse().ok()?);
    ((1..=12).contains(&mm) && (1..=31).contains(&dd)).then_some(mmdd)
}

/// The lines of the doc that sit under the `mmdd` date divider, up to the next date
/// divider. If the same day appears more than once (someone re-pasted a divider),
/// every block for it is included. `None` when the doc has no such divider at all,
/// so the caller can tell "wrong date" apart from "nothing matched".
pub fn date_section(doc_text: &str, mmdd: &str) -> Option<String> {
    let mut found = false;
    let mut inside = false;
    let mut out = Vec::new();
    for line in doc_text.lines() {
        if let Some(d) = date_divider(line) {
            inside = d == mmdd;
            found |= inside;
            continue;
        }
        if inside {
            out.push(line);
        }
    }
    found.then(|| out.join("\n"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum EveningStatus {
    /// In the day's section and online: nothing before the slug, or only an
    /// "uploaded" code such as YH / 00 / UP.
    Hit,
    /// In the day's section, but a bracketed tag or a configured marker before it
    /// says it never went online.
    NoOnline,
    /// Not in the day's section at all.
    NotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EveningMatch {
    pub status: EveningStatus,
    pub matched_line: Option<String>,
}

/// Whether an (already normalized) prefix holds a bracketed tag like `(YT)` or
/// `【勿上網】`. Fullwidth `（）` has been folded to `()` by `normalize_for_match`.
fn has_bracket_tag(prefix: &str) -> bool {
    static RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\([^()]*\)|【[^【】]*】").unwrap());
    RE.is_match(prefix)
}

/// Find `needle` in a normalized evening doc line, ignoring false prefix collisions
/// where the slug is immediately followed by an ASCII digit (e.g. a stray `合成新聞`
/// row must not match `合成新聞1800 SOT`).
fn find_evening_slug(hay: &str, needle: &str) -> Option<usize> {
    hay.match_indices(needle).find_map(|(idx, _)| {
        let after = &hay[idx + needle.len()..];
        let followed_by_digit = after.chars().next().is_some_and(|c| c.is_ascii_digit());
        (!followed_by_digit).then_some(idx)
    })
}

/// Classify one evening-rundown slug against one day's section of the doc.
///
/// Last matching line wins, for the same reason as `match_slug`: a later line is
/// whatever is currently true about the story.
pub fn match_evening(slug: &str, section_text: &str, no_online_markers: &[String]) -> EveningMatch {
    let needle = normalize_for_match(slug);
    let miss = EveningMatch { status: EveningStatus::NotFound, matched_line: None };
    if needle.is_empty() {
        return miss;
    }
    let markers: Vec<String> = no_online_markers
        .iter()
        .map(|m| normalize_for_match(m))
        .filter(|m| !m.is_empty())
        .collect();

    let mut result = None;
    for line in section_text.lines() {
        let hay = normalize_for_match(line);
        if let Some(idx) = find_evening_slug(&hay, &needle) {
            let prefix = &hay[..idx];
            let status = if has_bracket_tag(prefix) || markers.iter().any(|m| prefix.contains(m.as_str())) {
                EveningStatus::NoOnline
            } else {
                EveningStatus::Hit
            };
            result = Some(EveningMatch { status, matched_line: Some(line.trim().to_string()) });
        }
    }
    result.unwrap_or(miss)
}

#[cfg(test)]
mod evening_tests {
    use super::*;

    fn markers() -> Vec<String> {
        crate::config::EveningConfig::default().no_online_markers
    }

    // Synthetic doc: two days, slot dividers, a messy fullwidth/tab divider, and the
    // same slug on both days so the day boundary is what decides.
    const DOC: &str = "\
========1016========
合成昨日新聞1200 SOT 12:00:00
合成跨日新聞1800 SOT 18:00:00
＝＝＝＝ 1017\t＝＝＝＝
(X)合成頂端清單0600\t短SOT
======1200
合成排隊新聞1200 SOT 12:06:50 生活
(勿上網)合成保固新聞1200 SOT 12:10:00
YH 合成已上傳新聞1200 SOT 12:20:00
（國際）合成外電新聞1200 SOT 12:30:00
(抓新) 合成重貼新聞1200 SOT 12:40:00
======1800
合成跨日新聞1800 SOT 18:00:00
========1018========
合成明日新聞0600 SOT 06:00:00
";

    fn section() -> String {
        date_section(DOC, "1017").expect("1017 section")
    }

    #[test]
    fn section_stops_at_the_next_day_and_ignores_slot_dividers() {
        let s = section();
        assert!(s.contains("合成排隊新聞1200"));
        assert!(s.contains("======1800"), "slot dividers stay inside the day");
        assert!(!s.contains("合成昨日新聞1200"));
        assert!(!s.contains("合成明日新聞0600"));
    }

    #[test]
    fn a_missing_day_is_none_not_an_empty_section() {
        assert_eq!(date_section(DOC, "1231"), None);
    }

    #[test]
    fn a_time_slot_divider_is_not_a_date_divider() {
        assert_eq!(date_divider("======1200"), None);
        assert_eq!(date_divider("========0811========="), Some("0811".to_string()));
        // 有人把節次分隔線兩邊都打 =：只標整點的就是節次（v0.3.6）。
        for slot in ["====0900====", "====1500====", "========0000", "====2400====", "===1300==="] {
            assert_eq!(date_divider(slot), None, "{slot}");
        }
        assert_eq!(date_divider("＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝"), Some("1028".to_string()));
        assert_eq!(date_divider("=====1030====="), Some("1030".to_string()));
        assert_eq!(date_divider("=====1332====="), None);
    }

    #[test]
    fn plain_line_in_the_day_is_a_hit() {
        let r = match_evening("合成排隊新聞1200", &section(), &markers());
        assert_eq!(r.status, EveningStatus::Hit);
    }

    #[test]
    fn uploaded_codes_stay_selectable_for_a_rerun() {
        // A 1200 story re-run at 1800 already carries its uploaded prefix.
        assert_eq!(match_evening("合成已上傳新聞1200", &section(), &markers()).status, EveningStatus::Hit);
        for line in [
            "00 合成重播新聞1200 SOT",
            "UP 合成重播新聞1200 SOT",
            "03 合成重播新聞1200 SOT",
            "**合成重播新聞1200 SOT",
            "** 合成重播新聞1200 SOT",
            "＊＊合成重播新聞1200 SOT",
        ] {
            assert_eq!(match_evening("合成重播新聞1200", line, &markers()).status, EveningStatus::Hit, "{line}");
        }
    }

    #[test]
    fn any_bracketed_tag_means_it_never_went_online() {
        for line in [
            "(YT)合成平台新聞1800 SOT",
            "（ＹＴ）合成平台新聞1800 SOT",
            "(x/threads) 合成平台新聞1800 SOT",
            "【勿上網】合成平台新聞1800 SOT",
        ] {
            assert_eq!(match_evening("合成平台新聞1800", line, &markers()).status, EveningStatus::NoOnline, "{line}");
        }
    }

    #[test]
    fn a_grab_new_line_is_skipped_even_though_it_is_online() {
        assert_eq!(match_evening("合成重貼新聞1200", &section(), &markers()).status, EveningStatus::NoOnline);
        let fullwidth = "（抓新）合成重貼新聞1200 SOT";
        assert_eq!(match_evening("合成重貼新聞1200", fullwidth, &markers()).status, EveningStatus::NoOnline);
    }

    #[test]
    fn do_not_publish_markers_are_not_online_including_fullwidth_brackets() {
        for slug in ["合成保固新聞1200", "合成外電新聞1200", "合成頂端清單0600"] {
            assert_eq!(match_evening(slug, &section(), &markers()).status, EveningStatus::NoOnline, "{slug}");
        }
    }

    #[test]
    fn a_story_only_on_another_day_is_not_found() {
        let r = match_evening("合成昨日新聞1200", &section(), &markers());
        assert_eq!(r.status, EveningStatus::NotFound);
        assert_eq!(r.matched_line, None);
    }

    #[test]
    fn a_slug_on_two_days_only_reads_the_chosen_one() {
        assert_eq!(match_evening("合成跨日新聞1800", &section(), &markers()).status, EveningStatus::Hit);
        let other = date_section(DOC, "1018").unwrap();
        assert_eq!(match_evening("合成跨日新聞1800", &other, &markers()).status, EveningStatus::NotFound);
    }

    #[test]
    fn a_shorter_slug_does_not_match_a_longer_timecoded_slug_as_a_prefix() {
        // 沒有時間標的列（如改BS）不應因為前綴重疊就命中同名加 1800 的 SOT 稿。
        let line = "YH 合成流星報導1800 SOT 18:12:00 生活";
        let r = match_evening("合成流星報導", line, &markers());
        assert_eq!(r.status, EveningStatus::NotFound);
        assert_eq!(r.matched_line, None);
        // 時間標片段也不應誤中。
        assert_eq!(match_evening("合成流星報導18", line, &markers()).status, EveningStatus::NotFound);
        // 完整 slug 照常命中。
        assert_eq!(match_evening("合成流星報導1800", line, &markers()).status, EveningStatus::Hit);
        // 真的獨立出現（後面不是數字）仍會命中。
        assert_eq!(
            match_evening("合成流星報導", "YH 合成流星報導 改BS 18:13:00", &markers()).status,
            EveningStatus::Hit
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refresh() -> Vec<String> {
        vec!["抓新".to_string()]
    }

    // Synthetic rundown lines. Their *shapes* mirror what the live collaboration tool
    // produces -- date/section dividers, bracketed and numeric prefixes, a refresh tag
    // sitting directly before a slug and another buried further back, and fullwidth
    // punctuation -- because those shapes are what the matching rules turn on. The
    // wording is invented: real rundowns carry unpublished copy and are marked 勿上網.
    const DOC_TEXT: &str = "\
========0807========
(勿上網)合成保固報導0600 短sot
(勿上網)合成警務報導0630 短sot
======0600
03 合成開幕報導0600 BS 06：08：32
YH 合成氣象 06：24：02
======1800
03 合成飲料報導1200 SOT 12:06:50 中部中心 06/17
(抓新) 合成物價報導1800 SOT 18:17:54 生活
抓新 20後(合成事務所YT) 合成司法報導1800 SOT 19:02:27 中部中心 獨
合成颱風報導1530 直進 15:30:37
";

    #[test]
    fn the_tools_own_tel_marker_is_not_a_prefix_but_other_marks_still_are() {
        let doc = "\
(TEL)合成電連甲1400 SL 14:02:56 社
（ＴＥＬ）合成電連乙1400 電連 14:10:00
(TEL)(抓新)合成電連丙1400 SL 14:20:00
(TEL)(勿上網)合成電連丁1400 TEL 14:30:00
";
        assert_eq!(match_slug("合成電連甲1400", doc, &refresh()).status, MatchStatus::InDoc);
        assert_eq!(match_slug("合成電連乙1400", doc, &refresh()).status, MatchStatus::InDoc);
        assert_eq!(match_entry("合成電連丙1400", "14:25:00", doc, &refresh()).status, MatchStatus::KeepRefresh);
        assert_eq!(match_entry("合成電連丙1400", "14:20:00", doc, &refresh()).status, MatchStatus::InDoc);
        assert_eq!(match_slug("合成電連丁1400", doc, &refresh()).status, MatchStatus::Removed);
        // 晚報照舊：(TEL) 也是括號標記，算沒上網（使用者決定不改）。
        assert_eq!(match_evening("合成電連甲1400", doc, &[]).status, EveningStatus::NoOnline);
    }

    #[test]
    fn slug_with_no_prefix_is_already_in_the_doc() {
        let r = match_slug("合成颱風報導1530", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::InDoc);
        assert!(r.matched_line.is_some());
    }

    #[test]
    fn slug_missing_from_doc_entirely_is_to_cut() {
        let r = match_slug("完全沒出現的新聞0000", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::ToCut);
        assert_eq!(r.matched_line, None);
    }

    #[test]
    fn slug_with_non_refresh_prefix_is_removed() {
        let r = match_slug("合成保固報導0600", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn slug_with_numeric_prefix_is_removed() {
        let r = match_slug("合成飲料報導1200", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn slug_with_refresh_keyword_directly_before_is_kept() {
        let r = match_slug("合成物價報導1800", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh);
    }

    #[test]
    fn an_hour_in_brackets_before_the_slug_counts_as_a_regrab() {
        // (19)slug1800 = 抓 19 那節播出後的版本，跟 (抓新) 一樣（v0.3.7）。
        for line in [
            "(19)合成抓節次1800 SOT 18:20:00",
            "（19）合成抓節次1800",
            "00 ( 9 ) 合成抓節次1800",
            "(0)合成抓節次1800",
            "(25)合成抓節次1800",
            "(X/19)合成抓節次1800",
        ] {
            let r = match_slug("合成抓節次1800", line, &refresh());
            assert_eq!(r.status, MatchStatus::KeepRefresh, "{line}");
        }
        // 時間跟文件那行相同＝已經是抓回來的版本。
        let r = match_entry("合成抓節次1800", "18:20:00", "(19)合成抓節次1800 SOT 18:20:00", &refresh());
        assert_eq!(r.status, MatchStatus::InDoc);
        // 沒括號的 00、括號裡 3 位數以上、沒有數字的括號標記都不是抓新。
        for line in ["00 合成抓節次1800", "(2100)合成抓節次1800", "(X/threads)合成抓節次1800", "(YT)合成抓節次1800"] {
            let r = match_slug("合成抓節次1800", line, &refresh());
            assert_eq!(r.status, MatchStatus::Removed, "{line}");
        }
    }

    #[test]
    fn an_untimed_grab_line_in_the_same_show_is_the_same_airing() {
        // v0.3.31，11/16 拒外食狂嗆1200：工具寫 12:13:00，同事加 (抓新)，製作人把時間改成
        // 12:12:19 —— 同一節，不重寫。
        let kw = crate::config::MarkersConfig::default().refresh_keywords;
        let hm = |h: i64, m: i64| h * 3600 + m * 60;
        // 1300 併入 1200：11:40 ～ 13:55，13:00 再切開。
        let merged = ShowRange { show: "1200".into(), nominal: 12 * 3600, start: hm(11, 40), end: hm(13, 55), splits: vec![hm(13, 0)] };
        let at = |doc: &str, time: &str, r: Option<&ShowRange>| {
            match_entry_in_range("拒外食狂嗆1200", time, "1200", r, doc, &kw).status
        };
        let doc = "(抓新)(X/threads)拒外食狂嗆1200 sot 12：13：00  南
";
        assert_eq!(at(doc, "12:12:19", Some(&merged)), MatchStatus::InDoc, "同一節只是時間微調");
        assert_eq!(at(doc, "12:12:19", None), MatchStatus::KeepRefresh, "不知道節次範圍照舊");
        assert_eq!(at(doc, "13:20:00", Some(&merged)), MatchStatus::KeepRefresh, "合併時段裡 13 點又播一次");
        assert_eq!(at(doc, "12:59:59", Some(&merged)), MatchStatus::InDoc);
        // 硬時間之後、整點之前也算 1200。
        assert_eq!(at("(抓新)拒外食狂嗆1200 sot 11:50:00
", "12:30:00", Some(&merged)), MatchStatus::InDoc);
        // 文件那行在範圍外（上一節播的）照舊重抓。
        assert_eq!(at("(抓新)拒外食狂嗆1200 sot 11:20:00
", "12:10:00", Some(&merged)), MatchStatus::KeepRefresh);
        // (BS) 跟 (抓新) 同一套。
        assert_eq!(at("(BS)拒外食狂嗆1200 sot 12:13:00
", "12:12:19", Some(&merged)), MatchStatus::InDoc);
        // 帶時間的標記照舊看時間到了沒，不看同一節。
        assert_eq!(at("(抓12)拒外食狂嗆1200 sot 12:13:00
", "12:12:19", Some(&merged)), MatchStatus::KeepRefresh);
        // 抓新行沒寫時間：照舊直接抓。
        assert_eq!(at("(抓新)拒外食狂嗆1200
", "12:12:19", Some(&merged)), MatchStatus::KeepRefresh);
        // 沒合併的節次：1200 是 11:40 ～ 12:55，12:58 已經是 1300。
        let plain = ShowRange { show: "1200".into(), nominal: 12 * 3600, start: hm(11, 40), end: hm(12, 55), splits: vec![] };
        assert_eq!(at("(抓新)拒外食狂嗆1200 sot 12:58:00
", "12:12:19", Some(&plain)), MatchStatus::KeepRefresh);
        assert_eq!(at("(抓新)拒外食狂嗆1200 sot 11:45:00
", "12:50:00", Some(&plain)), MatchStatus::InDoc);
        // 跨午夜：2400 節 23:55 ～ 00:55，23:58 和 00:20 是同一節。
        let late = ShowRange { show: "2400".into(), nominal: 0, start: -hm(0, 5), end: hm(0, 55), splits: vec![] };
        assert_eq!(at("(抓新)拒外食狂嗆1200 sot 23:58:00
", "00:20:00", Some(&late)), MatchStatus::InDoc);
    }

    #[test]
    fn a_grab_mark_with_an_hour_waits_until_the_story_airs_at_or_after_that_hour() {
        // v0.3.20：(抓18) 輝達打異議1200 —— 排在 18:00 以前的節次先不抓。
        let kw = crate::config::MarkersConfig::default().refresh_keywords;
        let doc = "(抓18)輝達打異議1200 SOT 12:47:58 國\n";
        let at = |time: &str| match_entry("輝達打異議1200", time, doc, &kw).status;
        assert_eq!(at("12:47:58"), MatchStatus::InDoc, "同時間＝就是那一版");
        assert_eq!(at("14:20:00"), MatchStatus::InDoc, "還沒到 18 點，先等");
        assert_eq!(at("17:59:59"), MatchStatus::InDoc);
        assert_eq!(at("18:00:00"), MatchStatus::KeepRefresh, "18 點整就抓");
        assert_eq!(at("18:44:00"), MatchStatus::KeepRefresh);
        assert_eq!(at("00:30:00"), MatchStatus::KeepRefresh, "0100 那節在 23 點之後");
        // 卡片沒有累積時間（手動載入）：看它所在的節次。
        let in_show = |show: &str| match_entry_in_show("輝達打異議1200", "", show, doc, &kw).status;
        assert_eq!(in_show("1500"), MatchStatus::InDoc, "1500 節還沒到 18");
        assert_eq!(in_show("1800"), MatchStatus::KeepRefresh);
        assert_eq!(in_show("0100"), MatchStatus::KeepRefresh, "0100 節在 18 之後");
        // 連節次都不知道：照舊直接抓。
        assert_eq!(in_show(""), MatchStatus::KeepRefresh);
        assert_eq!(match_entry("輝達打異議1200", "", doc, &kw).status, MatchStatus::KeepRefresh);
    }

    #[test]
    fn every_way_of_writing_a_grab_hour_is_understood() {
        let kw = crate::config::MarkersConfig::default().refresh_keywords;
        // (寫法, 剛好沒到, 剛好到)
        let cases = [
            ("(抓18)", "17:59:00", "18:00:00"),
            ("抓18 ", "17:59:00", "18:00:00"),
            ("(抓 18)", "17:59:00", "18:00:00"),
            ("抓18後 ", "17:59:00", "18:00:00"),
            ("（抓１８）", "17:59:00", "18:00:00"),
            ("(19)", "18:59:00", "19:00:00"),
            ("(X/19)", "18:59:00", "19:00:00"),
            ("抓新 20後(合成事務所YT) ", "19:59:00", "20:00:00"),
            ("(抓1830)", "18:29:00", "18:30:00"),
            ("(抓23)", "22:59:00", "00:30:00"),
            ("(25)", "00:59:00", "01:00:00"),
            ("(抓0)", "23:59:00", "00:00:00"),
        ];
        for (mark, before, after) in cases {
            let doc = format!("{mark}合成抓節次1200 SOT 12:00:00\n");
            assert_eq!(match_entry("合成抓節次1200", before, &doc, &kw).status, MatchStatus::InDoc, "{mark} {before}");
            assert_eq!(match_entry("合成抓節次1200", after, &doc, &kw).status, MatchStatus::KeepRefresh, "{mark} {after}");
        }
        // 沒有時間的標記：時間不同就抓（不變）。
        for mark in ["(抓新)", "(BS)", "抓新 "] {
            let doc = format!("{mark}合成抓節次1200 SOT 12:00:00\n");
            assert_eq!(match_entry("合成抓節次1200", "12:30:00", &doc, &kw).status, MatchStatus::KeepRefresh, "{mark}");
        }
        // (2100) 沒有「抓」：本來就不是抓新標記，不變。
        let doc = "(2100)合成抓節次1200 SOT 12:00:00\n";
        assert_eq!(match_entry("合成抓節次1200", "22:00:00", doc, &kw).status, MatchStatus::Removed);
    }

    #[test]
    fn slug_with_refresh_keyword_buried_earlier_in_prefix_is_kept() {
        // spec: any non-empty prefix containing the refresh keyword counts, not just
        // an exact "(抓新)" tag -- "抓新 20後(合成事務所YT) " should still match.
        let r = match_slug("合成司法報導1800", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh);
    }

    #[test]
    fn fullwidth_and_halfwidth_slugs_compare_equal() {
        let r = match_slug("合成保固報導０６００", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn empty_slug_is_to_cut_not_a_false_match() {
        let r = match_slug("", DOC_TEXT, &refresh());
        assert_eq!(r.status, MatchStatus::ToCut);
        assert_eq!(r.matched_line, None);
    }

    // --- Repeat writes: the last occurrence of a slug is what currently matters ---

    const REPEAT_DOC: &str = "\
(抓新)為鸚鵡砸親1100 slive 11:02:06
普渡丟鈔票1100 TEL 11:07:43 中
為鸚鵡砸親1100 slive 11:02:06
";

    #[test]
    fn once_this_tool_has_written_the_plain_line_the_slug_reads_as_already_in_the_doc() {
        // Screenshot scenario: the original (抓新) request line is still first, but a
        // second, unprefixed occurrence was appended by this tool's own write-back.
        // The first-line-wins rule used to keep reporting KeepRefresh forever and
        // re-append the story on every re-run; the last line is what is actually true.
        let r = match_slug("為鸚鵡砸親1100", REPEAT_DOC, &refresh());
        assert_eq!(r.status, MatchStatus::InDoc);
        assert_eq!(r.matched_line.as_deref(), Some("為鸚鵡砸親1100 slive 11:02:06"));
    }

    #[test]
    fn a_fresh_refresh_tag_appended_after_a_plain_line_asks_for_a_re_paste_again() {
        // The reverse direction: a story already written plain, then someone adds a
        // new (抓新) request below it. The last line must win here too.
        let doc = "為鸚鵡砸親1100 slive 11:02:06\n(抓新)為鸚鵡砸親1100 slive 11:02:06\n";
        let r = match_slug("為鸚鵡砸親1100", doc, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh);
    }

    #[test]
    fn three_occurrences_still_resolve_on_the_last_one_not_a_count() {
        let doc = "\
(抓新)重播新聞0900 SOT 09:00:00
重播新聞0900 SOT 09:00:00
03 重播新聞0900 SOT 09:00:00
";
        let r = match_slug("重播新聞0900", doc, &refresh());
        assert_eq!(r.status, MatchStatus::Removed);
        assert_eq!(r.matched_line.as_deref(), Some("03 重播新聞0900 SOT 09:00:00"));
    }

    #[test]
    fn a_grab_new_line_for_the_same_time_reads_as_already_in_the_doc() {
        // Stale scrape: only the producer's request is there, not our written-back
        // line. The entry still at 12:40:00 is the version that line is about.
        let doc = "(抓新) 合成重貼新聞1200 SOT 12:40:00 生活\n";
        let r = match_entry("合成重貼新聞1200", "12:40:00", doc, &refresh());
        assert_eq!(r.status, MatchStatus::InDoc);
        assert!(r.matched_line.is_some(), "must read as already in the doc, not as new");
    }

    #[test]
    fn a_grab_new_line_for_a_different_time_still_asks_for_a_re_paste() {
        let doc = "(抓新) 合成重貼新聞1200 SOT 12:40:00 生活\n";
        let r = match_entry("合成重貼新聞1200", "13:05:10", doc, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh);
        // Single-digit hours and fullwidth colons still compare.
        let doc = "(抓新) 合成重貼新聞0900 SOT 9：05：00\n";
        assert_eq!(match_entry("合成重貼新聞0900", "09:05:00", doc, &refresh()).status, MatchStatus::InDoc);
    }

    #[test]
    fn a_bs_tag_works_like_grab_new_with_the_default_keywords() {
        // v0.3.19：稿件看不出來、棚內臨時改主播口述的，製作人在 slug 前面標 (BS)。
        // 同一個時間＝已經在文件；下一次換了時間（照常播 SOT）要重抓。
        let kw = crate::config::MarkersConfig::default().refresh_keywords;
        let doc = "(BS)賴瑞隆社工1500 SOT 16:38:13\n";
        assert_eq!(match_entry("賴瑞隆社工1500", "16:38:13", doc, &kw).status, MatchStatus::InDoc);
        assert_eq!(match_entry("賴瑞隆社工1500", "17:12:40", doc, &kw).status, MatchStatus::KeepRefresh);
        // 小寫、全形、括號前後有空白都算。
        for doc in ["(bs) 賴瑞隆社工1500 SOT 16:38:13\n", "（ＢＳ）賴瑞隆社工1500 SOT 16:38:13\n"] {
            assert_eq!(match_entry("賴瑞隆社工1500", "17:12:40", doc, &kw).status, MatchStatus::KeepRefresh, "{doc}");
        }
        // slug 後面的樣式欄寫 BS 不是標記：前綴是 03，照樣算已處理。
        let doc = "03 合成開幕報導0600 BS 06:08:32\n";
        assert_eq!(match_entry("合成開幕報導0600", "07:00:00", doc, &kw).status, MatchStatus::Removed);
    }

    #[test]
    fn a_grab_new_line_without_a_time_keeps_the_slug_only_rule() {
        let doc = "(抓新) 合成重貼新聞1200\n";
        let r = match_entry("合成重貼新聞1200", "12:40:00", doc, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh);
    }

    #[test]
    fn date_and_time_divider_lines_never_falsely_match_a_real_slug() {
        let r = match_slug("0807", DOC_TEXT, &refresh());
        // "0807" is a substring of the date divider "========0807========";
        // the divider itself has no real slug semantics but the substring search
        // will still find it -- prefix is "========" (non-empty, no refresh
        // keyword), so it resolves to Removed rather than crashing or panicking.
        assert_eq!(r.status, MatchStatus::Removed);
    }
}

#[cfg(test)]
mod day_tests {
    use super::*;

    fn refresh() -> Vec<String> {
        vec!["抓新".to_string()]
    }

    fn strip() -> Vec<String> {
        ["最新》", "獨家》", "(勿上網)", "(版權問題)", "(可上網)"].iter().map(|s| s.to_string()).collect()
    }

    // Two days in the doc, the same slugs reused across them, in the tool's own
    // four-line write format (header, title, body, keywords).
    const DOC: &str = "\
==========1025==========
季瑩氣象2100 SOT 21:05:00 生活
明天北部轉涼 早晚溫差大
合成昨日氣象內文。
氣象 轉涼

UP 北投強風垮1800 SOT 18:10:00 社會
最新》北投強風！路樹倒塌「壓車」
合成昨日強風內文。
強風 路樹

(抓新) 合成重貼新聞1800 SOT 18:30:00
合成重貼標題
合成內文。

北投路樹1800 SOT 18:40:00
==========1026==========
淑麗氣象0900 SOT 09:05:00 生活
今天各地回溫
合成今日內文。

蔣萬安直進 直進 16:00:00
";

    fn days() -> DaySections {
        day_sections(DOC, "1026", "1025")
    }

    fn q<'a>(slug: &'a str, title: &'a str) -> EntryQuery<'a> {
        EntryQuery {
            slug,
            time: "",
            title,
            show: "",
            range: None,
            divider_position: crate::config::DividerPosition::Before,
        }
    }

    fn check(slug: &str, title: &str) -> MatchResult {
        match_in_days(q(slug, title), &days(), DOC, &refresh(), Some(&strip()))
    }

    #[test]
    fn yesterdays_slug_with_a_different_title_is_new() {
        let r = check("季瑩氣象2100", "今晚雨勢趨緩 明起回暖");
        assert_eq!(r.status, MatchStatus::ToCut);
        assert_eq!(r.matched_line, None);
    }

    #[test]
    fn yesterdays_story_with_the_same_title_is_a_rerun_already_uploaded() {
        // Only punctuation and the 最新》 prefix differ.
        let r = check("北投強風垮1800", "北投強風 路樹倒塌壓車");
        assert_eq!(r.status, MatchStatus::Removed);
        assert!(r.cross_day);
        assert_eq!(r.matched_line.as_deref(), Some("UP 北投強風垮1800 SOT 18:10:00 社會"));
    }

    #[test]
    fn a_story_flagged_for_regrab_yesterday_is_written_again_today() {
        // (抓新) 前一天沒上，隔天自然要重抓：跟新稿一樣（v0.3.5）。
        let r = check("合成重貼新聞1800", "合成重貼標題");
        assert_eq!(r.status, MatchStatus::ToCut);
        assert_eq!(r.matched_line, None);
        assert!(!r.cross_day);
    }

    #[test]
    fn yesterdays_unmarked_line_with_the_same_title_was_never_handled_so_it_is_written() {
        // 前一天 slug 前面沒標記＝還沒處理（v0.3.5）。
        let r = check("季瑩氣象2100", "明天北部轉涼，早晚溫差大");
        assert_eq!(r.status, MatchStatus::ToCut);
        assert_eq!(r.matched_line, None);
        assert!(!r.cross_day);
    }

    #[test]
    fn yesterdays_hour_regrab_is_written_again_today() {
        let doc = "=====1028=====\n(19)合成抓節次1800 SOT 18:20:00\n抓節次標題\n=====1029=====\n";
        let d = day_sections(doc, "1029", "1028");
        let r = match_in_days(q("合成抓節次1800", "抓節次標題"), &d, doc, &refresh(), Some(&strip()));
        assert_eq!(r.status, MatchStatus::ToCut);
        assert!(!r.cross_day);
    }

    #[test]
    fn slot_dividers_typed_with_equals_on_both_sides_do_not_cut_the_day() {
        // 2026/10/29 實測：1028 段落在 ====0900==== 被切斷，只讀到 132 行，跨天 0 則。
        let doc = "\
＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝
======0700
早上稿0700 SOT 07:05:00
早上標題

====0900====
九點稿0900 SOT 09:05:00
九點標題

====1300====
========22 2300
00 蘇替英圓夢2100 SOT 21:12:56 政治
蔡英文喊幫自己圓新北市長夢想 蘇：一定完成

＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝
====0900====
今天稿0900 SOT 09:01:00
";
        let d = day_sections(doc, "1029", "1028");
        let previous = d.previous.as_deref().unwrap();
        assert!(previous.contains("====0900===="));
        assert!(previous.contains("00 蘇替英圓夢2100"), "{previous}");
        assert!(!previous.contains("今天稿0900"));
        assert!(d.today.as_deref().unwrap().contains("今天稿0900"));
        assert_eq!(d.today_header.as_deref(), Some("＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝"));
        let r = match_in_days(q("蘇替英圓夢2100", "蔡英文喊幫自己圓新北市長夢想 蘇：一定完成"), &d, doc, &refresh(), Some(&strip()));
        assert_eq!(r.status, MatchStatus::Removed);
        assert!(r.cross_day);
    }

    #[test]
    fn the_1028_reruns_reported_on_1029() {
        // 2026/10/29 實測：1028 晚上的重播在 1029 早上被當新稿寫進去。
        let doc = "\
＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝
========1800
球棒砸美容1800 SOT 18:20:00 社會
球棒砸美容院 店員嚇壞

========22 2300
00 蘇替英圓夢2100 SOT 21:12:56 政治
蔡英文喊幫自己圓新北市長夢想 蘇：一定完成
合成內文。

========0000
＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝
";
        let d = day_sections(doc, "1029", "1028");
        assert!(d.previous.is_some());
        let rerun = match_in_days(q("蘇替英圓夢2100", "蔡英文喊幫自己圓新北市長夢想 蘇：一定完成"), &d, doc, &refresh(), Some(&strip()));
        assert_eq!(rerun.status, MatchStatus::Removed);
        assert!(rerun.cross_day);
        let unhandled = match_in_days(q("球棒砸美容1800", "球棒砸美容院 店員嚇壞"), &d, doc, &refresh(), Some(&strip()));
        assert_eq!(unhandled.status, MatchStatus::ToCut);
        assert_eq!(
            previous_day_lines("蘇替英圓夢2100", &d, &strip()),
            [("00 蘇替英圓夢2100 SOT 21:12:56 政治".to_string(), normalize_title("蔡英文喊幫自己圓新北市長夢想蘇一定完成", &strip()))]
        );
    }

    #[test]
    fn without_a_title_on_either_side_only_today_counts() {
        assert_eq!(check("北投強風垮1800", "").status, MatchStatus::ToCut);
        // Yesterday's line is the last one of its day: no title under it.
        assert_eq!(check("北投路樹1800", "北投路樹").status, MatchStatus::ToCut);
    }

    #[test]
    fn todays_section_decides_when_the_slug_is_there() {
        let r = check("淑麗氣象0900", "完全不同的標題");
        assert_eq!(r.status, MatchStatus::InDoc);
        assert!(!r.cross_day);
    }

    #[test]
    fn a_hand_added_line_without_a_prefix_reads_as_already_in_the_doc() {
        // The user typed it in by hand after it never got written automatically.
        let r = check("蔣萬安直進", "最新》蔣萬安直進標題");
        assert_eq!(r.status, MatchStatus::InDoc);
        assert_eq!(r.matched_line.as_deref(), Some("蔣萬安直進 直進 16:00:00"));
    }

    #[test]
    fn turning_cross_day_matching_off_ignores_yesterday() {
        let r = match_in_days(q("北投強風垮1800", "北投強風路樹倒塌壓車"), &days(), DOC, &refresh(), None);
        assert_eq!(r.status, MatchStatus::ToCut);
    }

    #[test]
    fn a_missing_today_section_means_nothing_from_today_matches() {
        let d = day_sections(DOC, "1027", "1026");
        assert_eq!(d.today, None);
        assert!(d.has_dividers);
        assert_eq!(d.today_header.as_deref(), Some("==========1027=========="));
        // 淑麗氣象0900 is in 1026 (now the previous day) with this title, unmarked:
        // never handled, so it is written (v0.3.5).
        let r = match_in_days(q("淑麗氣象0900", "今天各地回溫"), &d, DOC, &refresh(), Some(&strip()));
        assert!(!r.cross_day);
        assert_eq!(r.status, MatchStatus::ToCut);
        let r = match_in_days(q("北投強風垮1800", "北投強風路樹倒塌壓車"), &day_sections(DOC, "1026", "1025"), DOC, &refresh(), Some(&strip()));
        assert!(r.cross_day);
    }

    #[test]
    fn the_header_copies_the_last_dividers_shape() {
        let doc = "＝＝＝＝ 1025 ＝＝＝＝\n內容\n=====1026=====\n";
        assert_eq!(day_sections(doc, "1027", "1026").today_header.as_deref(), Some("=====1027====="));
        let wide = "＝＝＝＝ １０２６ ＝＝＝＝\n";
        assert_eq!(day_sections(wide, "1027", "1026").today_header.as_deref(), Some("＝＝＝＝ 1027 ＝＝＝＝"));
    }

    #[test]
    fn a_doc_without_any_date_divider_falls_back_to_the_whole_doc() {
        let doc = "UP 北投強風垮1800 SOT\n";
        let d = day_sections(doc, "1026", "1025");
        assert!(!d.has_dividers);
        assert_eq!(d.today_header, None);
        let r = match_in_days(q("北投強風垮1800", ""), &d, doc, &refresh(), Some(&strip()));
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn title_normalization_drops_prefixes_markers_spaces_and_punctuation() {
        assert_eq!(
            normalize_title("最新》 北投強風！路樹倒塌「壓車」(勿上網)", &strip()),
            normalize_title("北投強風 路樹倒塌壓車", &strip())
        );
        assert_eq!(normalize_title("ＡＢＣ．測試，", &strip()), "abc測試");
    }
}

// --- 時間校正（v0.3.9） -------------------------------------------------------------
//
// 文稿編輯會校正 rundown 的時間，大家又以文稿時間為準，所以協作文件裡已經寫進去的
// 稿要跟著 rundown 改時間。只改今天段落裡、時間落在那一節範圍內的行：範圍外的同
// slug 行是別節的播出紀錄（17:04 的 1700 重播），不是這一節的。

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

/// 要改的一行。`line` 是整份文件的第幾行（0 起算），`offset` 是時間在那一行裡的
/// UTF-16 位置（Quill 用的單位）。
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

/// 全形英數符號轉半形（一個字元對一個字元，位置不變）。
fn fold_char(c: char) -> char {
    let code = c as u32;
    if (0xFF01..=0xFF5E).contains(&code) {
        char::from_u32(code - 0xFEE0).unwrap_or(c)
    } else if code == 0x3000 {
        ' '
    } else {
        c
    }
}

/// `from` 之後第一個時間：`18:05:52`、`18：05：52`（折成半形後一樣）、`180552`。
/// 前後不能緊接數字（`1800` 的 slug 尾巴、`2026110` 這種不算）。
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

/// slug 在這一行（已折半形）的結束位置。slug 後面緊接英數字或 `-` 就是另一個 slug
/// （`甲1800-1`），不算。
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

/// `HH:MM:SS` → 秒。
fn clock_secs(s: &str) -> Option<i64> {
    let p: Vec<i64> = s.trim().split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    match p[..] {
        [h, m, s] if m < 60 && s < 60 => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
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

/// 一行在今天段落裡、含某個 slug 的候選。
struct Candidate<'a> {
    line: usize,
    text: &'a str,
    spot: TimeSpot,
}

/// 依今天段落和 rundown 已播出的列，算出要改時間的行。
///
/// - 只看 `today` 日期分隔線底下的行；文件沒有今天的分隔線就什麼都不改。
/// - 同一節同一個 slug：範圍內的行（不含抓新行）和 rundown 的列各自依時間排序後一對一
///   配對，數量不同就不改。時間一樣的不列出來。
/// - 範圍外的行是別節的播出紀錄，不改也不參與配對。
/// - 新舊時間差超過 `max_delta_minutes` 不改：編輯把播過的稿直接挪到後面重播，rundown
///   上那一列的時間會跳很多，文件那行是上一次的播出紀錄（v0.3.10）。
pub fn plan_time_corrections(
    doc_text: &str,
    today: &str,
    rows: &[TimeRow],
    refresh_keywords: &[String],
    max_delta_minutes: u32,
) -> TimePlan {
    let mut plan = TimePlan::default();
    let mut inside = false;
    let mut found = false;
    let mut seen_show_divider = false;
    let mut lines: Vec<(usize, &str, bool)> = Vec::new();
    for (n, line) in doc_text.lines().enumerate() {
        if let Some(d) = date_divider(line) {
            inside = d == today;
            found |= inside;
            if inside {
                seen_show_divider = false;
            }
            continue;
        }
        if inside {
            if is_show_divider(line) {
                seen_show_divider = true;
            }
            lines.push((n, line, !seen_show_divider));
        }
    }
    if !found {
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
        let needle: Vec<char> = normalize_for_match(slug).chars().collect();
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
            let Some(end) = slug_end(&folded, &needle) else { continue };
            let start = end - needle.len();
            let prefix: String = folded[..start].iter().collect();
            let norm_prefix = normalize_for_match(&prefix);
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

/// 同一行、同一個新時間連續 `need` 輪都提出才改（排播調整到一半不要來回改）。回傳
/// (這一輪可以改的, 還在等的數量)。這一輪沒提出的行從紀錄裡拿掉，下次重新算。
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

#[cfg(test)]
mod time_tests {
    use super::*;

    fn refresh() -> Vec<String> {
        crate::config::MarkersConfig::default().refresh_keywords
    }

    /// 1800 節次：範圍 17:43:30 ～ 19:55:00。
    fn row(slug: &str, time: &str) -> TimeRow {
        TimeRow {
            show: "1800".into(),
            slug: slug.into(),
            time: time.into(),
            nominal: 18 * 3600,
            start: 17 * 3600 + 43 * 60 + 30,
            end: 19 * 3600 + 55 * 60,
        }
    }

    fn doc(body: &str) -> String {
        format!("========1031========\n合成昨天1800 SOT 18:05:52\n========1101========\n{body}")
    }

    fn fix(body: &str, rows: &[TimeRow]) -> TimePlan {
        plan_time_corrections(&doc(body), "1101", rows, &refresh(), 10)
    }

    fn changes(p: &TimePlan) -> Vec<(String, String)> {
        p.corrections.iter().map(|c| (c.old_time.clone(), c.new_time.clone())).collect()
    }

    #[test]
    fn a_line_in_the_same_show_takes_the_rundown_time() {
        let p = fix("合成掃街1800 SOT 18:05:52 社會\n標題", &[row("合成掃街1800", "18:01:51")]);
        assert_eq!(changes(&p), vec![("18:05:52".into(), "18:01:51".into())]);
        let c = &p.corrections[0];
        assert_eq!(c.line, 3);
        assert_eq!(c.line_text, "合成掃街1800 SOT 18:05:52 社會");
        assert_eq!(c.offset, "合成掃街1800 SOT ".encode_utf16().count());
    }

    #[test]
    fn the_same_time_needs_no_correction() {
        let p = fix("合成掃街1800 SOT 18:01:51", &[row("合成掃街1800", "18:01:51")]);
        assert!(p.corrections.is_empty());
        assert!(p.skips.is_empty());
    }

    #[test]
    fn a_prefixed_line_is_corrected_and_keeps_its_prefix() {
        let p = fix("UP 合成撞立院1800 SOT 18:07:58", &[row("合成撞立院1800", "18:03:57")]);
        assert_eq!(changes(&p), vec![("18:07:58".into(), "18:03:57".into())]);
        assert_eq!(p.corrections[0].offset, "UP 合成撞立院1800 SOT ".encode_utf16().count());
        let p = fix("(X)合成撞立院1800 SOT 18:07:58", &[row("合成撞立院1800", "18:03:57")]);
        assert_eq!(p.corrections.len(), 1);
    }

    #[test]
    fn tab_separated_fullwidth_colons_keep_their_style() {
        let p = fix("合成占床1800\tSOT\t18：11：58", &[row("合成占床1800", "18:17:06")]);
        assert_eq!(changes(&p), vec![("18：11：58".into(), "18：17：06".into())]);
        assert_eq!(p.corrections[0].offset, "合成占床1800\tSOT\t".encode_utf16().count());
    }

    #[test]
    fn a_compact_time_stays_compact() {
        let p = fix("合成占床1800 SOT 181158", &[row("合成占床1800", "18:17:06")]);
        assert_eq!(changes(&p), vec![("181158".into(), "181706".into())]);
    }

    #[test]
    fn a_line_outside_the_show_range_is_another_airing() {
        // 1800 範圍從 17:43:30 開始：17:04:21 是 1700 那節的播出紀錄。
        let p = fix("合成砍倒地1800 SOT 17:04:21", &[row("合成砍倒地1800", "18:05:27")]);
        assert!(p.corrections.is_empty());
        assert_eq!(p.skips.len(), 1);
        assert!(p.skips[0].contains("範圍外"), "{:?}", p.skips);
    }

    #[test]
    fn the_range_is_not_limited_to_the_hour() {
        let p = fix("合成晚段1800 SOT 18:56:00", &[row("合成晚段1800", "19:03:00")]);
        assert_eq!(changes(&p), vec![("18:56:00".into(), "19:03:00".into())]);
    }

    #[test]
    fn a_story_moved_to_air_again_keeps_its_first_airing() {
        // 17:45 播完，編輯直接把同一列拖到 19:05 再播：文件那行是 17:45 那次的紀錄。
        let p = fix("合成挪稿1800 SOT 17:45:00", &[row("合成挪稿1800", "19:05:00")]);
        assert!(p.corrections.is_empty());
        assert!(p.skips[0].contains("差 80 分鐘，超過上限 10 分鐘"), "{:?}", p.skips);
        // 剛好 10 分鐘還算校正。
        let p = fix("合成挪稿1800 SOT 18:00:00", &[row("合成挪稿1800", "18:10:00")]);
        assert_eq!(p.corrections.len(), 1);
    }

    #[test]
    fn a_refresh_line_is_never_corrected() {
        for prefix in ["(抓新)", "(19)", "(X/19)"] {
            let p = fix(&format!("{prefix}合成重貼1800 SOT 18:05:52"), &[row("合成重貼1800", "18:01:51")]);
            assert!(p.corrections.is_empty(), "{prefix}");
            assert!(p.skips[0].contains("抓新"), "{:?}", p.skips);
        }
    }

    #[test]
    fn the_previous_day_is_never_corrected() {
        // doc() 前一天段落裡有 合成昨天1800 18:05:52，今天沒有。
        let p = fix("合成別則1800 SOT 18:00:00", &[row("合成昨天1800", "18:01:51")]);
        assert!(p.corrections.is_empty());
        assert!(p.skips.is_empty());
    }

    #[test]
    fn no_today_divider_means_no_corrections() {
        let p = plan_time_corrections("========1031========\n合成掃街1800 SOT 18:05:52", "1101", &[row("合成掃街1800", "18:01:51")], &refresh(), 10);
        assert!(p.corrections.is_empty());
    }

    #[test]
    fn two_rows_and_two_lines_pair_in_time_order() {
        let body = "合成雙1800 SOT 18:30:00\n標題\n合成雙1800 SOT 18:10:00\n標題";
        let p = fix(body, &[row("合成雙1800", "18:32:00"), row("合成雙1800", "18:12:00")]);
        let mut got = changes(&p);
        got.sort();
        assert_eq!(got, vec![("18:10:00".into(), "18:12:00".into()), ("18:30:00".into(), "18:32:00".into())]);
        let early = p.corrections.iter().find(|c| c.old_time == "18:10:00").unwrap();
        assert_eq!((early.line, early.ordinal), (5, 0));
    }

    #[test]
    fn two_rows_and_one_line_are_left_alone() {
        let p = fix("合成雙1800 SOT 18:10:00", &[row("合成雙1800", "18:12:00"), row("合成雙1800", "18:32:00")]);
        assert!(p.corrections.is_empty());
        assert!(p.skips[0].contains("無法配對"), "{:?}", p.skips);
    }

    #[test]
    fn a_longer_slug_sharing_the_prefix_is_a_different_story() {
        let p = fix("合成甲1800-1 SOT 18:05:52", &[row("合成甲1800", "18:01:51")]);
        assert!(p.corrections.is_empty());
    }

    #[test]
    fn a_line_without_a_time_stops_that_slug_for_this_round() {
        let p = fix("合成甲1800 SOT\n合成甲1800 SOT 18:05:52", &[row("合成甲1800", "18:01:51")]);
        assert!(p.corrections.is_empty());
        assert!(p.skips[0].contains("找不到時間"), "{:?}", p.skips);
    }

    #[test]
    fn the_midnight_show_compares_across_zero() {
        // 2400：範圍 23:55:00 ～ 隔天 01:00:00，時間軸以 24:00 為準。
        let r = TimeRow {
            show: "2400".into(),
            slug: "合成午夜2400".into(),
            time: "00:03:00".into(),
            nominal: 24 * 3600,
            start: 23 * 3600 + 55 * 60,
            end: 25 * 3600,
        };
        let p = fix("合成午夜2400 SOT 23:58:00", std::slice::from_ref(&r));
        assert_eq!(changes(&p), vec![("23:58:00".into(), "00:03:00".into())]);
        let p = fix("合成午夜2400 SOT 22:58:00", &[r]);
        assert!(p.corrections.is_empty(), "22:58 是 2200 的播出紀錄");
    }

    #[test]
    fn a_single_digit_hour_is_kept_as_typed() {
        let mut r = row("合成早1800", "09:01:00");
        (r.nominal, r.start, r.end) = (9 * 3600, 8 * 3600 + 55 * 60, 10 * 3600);
        let p = fix("合成早1800 SOT 9:05:00", &[r.clone()]);
        assert_eq!(changes(&p), vec![("9:05:00".into(), "9:01:00".into())]);
        r.time = "10:01:00".into();
        r.end = 11 * 3600;
        let p = fix("合成早1800 SOT 9:58:00", &[r]);
        assert_eq!(changes(&p), vec![("9:58:00".into(), "10:01:00".into())]);
    }

    #[test]
    fn a_new_time_must_hold_for_two_rounds() {
        let mut streaks = TimeStreaks::new();
        let body = "合成掃街1800 SOT 18:05:52";
        let round = |streaks: &mut TimeStreaks, time: &str| {
            let p = fix(body, &[row("合成掃街1800", time)]);
            stable_corrections(streaks, &p.corrections, 2)
        };
        assert_eq!(round(&mut streaks, "18:01:51").0.len(), 0, "first sighting waits");
        // 下一輪又變回文件的時間：沒有要改的，紀錄清掉。
        assert_eq!(round(&mut streaks, "18:05:52"), (vec![], 0));
        assert_eq!(round(&mut streaks, "18:01:51").1, 1, "starts counting again");
        let (ready, waiting) = round(&mut streaks, "18:01:51");
        assert_eq!((ready.len(), waiting), (1, 0));
        assert_eq!(ready[0].new_time, "18:01:51");
        // 換成另一個新時間就重來。
        assert_eq!(round(&mut streaks, "18:02:00").1, 1);
    }

    #[test]
    fn a_vanished_row_changes_nothing() {
        let p = fix("合成掃街1800 SOT 18:05:52", &[]);
        assert_eq!(p, TimePlan::default());
    }

    #[test]
    fn fullwidth_digits_stay_fullwidth() {
        let p = fix("合成全形1800 SOT １８：０５：５２", &[row("合成全形1800", "18:01:51")]);
        assert_eq!(changes(&p), vec![("１８：０５：５２".into(), "１８：０１：５１".into())]);
    }
}

// ---- 寫入前的最後一道確認（v0.3.12；v0.3.14 改成逐則傳入）----

/// 一段準備寫進協作文件的文字：一則稿（有 `slug`），或節次分隔線／節目分隔線（沒有）。
///
/// 前端把每一則稿的輸出文字**分開**傳進來，這裡不再從整串文字反推「哪幾行是同一則」。
/// v0.3.12 是用空行切區塊、兩行以上算一則稿，但實際的輸出是「表頭＋標題」空一行再接
/// 「內文＋關鍵字」，一則稿會被切成兩塊：
/// - 有關鍵字的稿被算成兩則 → 條目數對不上 → 整份放棄過濾（防重複寫入對一般稿幾乎沒作用）；
/// - 沒有關鍵字的稿（勿上網），內文是單獨一行，被當成分隔線 → 表頭被濾掉時內文留下來，
///   文件裡多一段**沒有 slug、沒有標題**的內文（2026/11/10 08:38～08:40 就是這樣）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WritePart {
    pub text: String,
    /// 稿件的 slug；分隔線沒有。
    #[serde(default)]
    pub slug: Option<String>,
}

/// 把一份「準備寫進協作文件」的內容，濾掉已經在文件裡的部分。
#[derive(Debug, Clone, PartialEq)]
pub struct WriteFilter {
    /// 濾過之後真正要寫的文字；全部都已經在文件裡時是空字串。
    pub text: String,
    /// 被濾掉的 slug（或分隔線），給紀錄與畫面用。
    pub dropped: Vec<String>,
}

/// 兩台電腦同時開自動寫入時，各自的「要寫哪幾則」是本機狀態，彼此不知道對方在寫。
/// 比對跟寫入之間隔著產生關鍵字的那幾十秒，期間對方寫進去的東西這邊看不到，於是
/// 同一則稿會被寫兩次（關鍵字還不一樣，因為兩台各問各的 Gemini）。
///
/// 這個函式配合呼叫端在「同一個協作操作裡重新讀一次文件」使用：把危險窗從
/// 「關鍵字產生的那幾十秒」縮到「重新讀到寫入之間」。注意這是**降低機率不是保證**
/// —— Yjs 的同步延遲仍有零點幾秒，兩台在那個瞬間交錯還是會重複。真正的保證只有
/// 「同一時間只開一台自動寫入」。
///
/// - **只看今天的段落**（沒有任何日期分隔線才退回整份），跟主比對一致。看整份的話，
///   昨天文件裡同 slug 的乾淨一行（隔天重播的稿）會讓今天該寫的稿被濾掉，分隔線
///   `==== 09 ====` 更是每天都會被昨天的同一行擋掉。
/// - 稿件：今天的段落裡已經有乾乾淨淨的一行（`InDoc`）才整則濾掉。`(抓新)` 要求重貼、
///   或前面有其他標記的，維持原本行為不動。
/// - 分隔線：今天的段落裡已經有一模一樣的一行就濾掉。
/// - `header`（今天的日期分隔線）：文件裡已經有今天的段落就不用補；所有內容都被濾掉
///   時也不會單獨寫。寫的時候跟內容之間只隔一個換行，跟 `withDateHeader` 一樣。
pub fn filter_write_parts(
    parts: &[WritePart],
    header: Option<&str>,
    doc_text: &str,
    today: &str,
    previous: &str,
    refresh_keywords: &[String],
) -> WriteFilter {
    filter_write_parts_with_prelist(parts, header, &[], doc_text, today, previous, refresh_keywords)
}

/// `filter_write_parts`，另外帶預列清單（v0.3.23，`(X)slug<Tab>樣式` 一行一則）：寫入當下
/// 今天的段落還是空的（或還沒有）才放，放在日期分隔線和第一則內容之間。不是空的就表示
/// 有人手補了、或別台先寫了，整份不放。
pub fn filter_write_parts_with_prelist(
    parts: &[WritePart],
    header: Option<&str>,
    prelist: &[String],
    doc_text: &str,
    today: &str,
    previous: &str,
    refresh_keywords: &[String],
) -> WriteFilter {
    let days = day_sections(doc_text, today, previous);
    let scope: &str = if days.has_dividers { days.today.as_deref().unwrap_or("") } else { doc_text };
    let scope_lines: Vec<&str> = scope.lines().map(str::trim).collect();

    let mut kept: Vec<String> = Vec::new();
    let mut dropped = Vec::new();
    for part in parts {
        if part.text.trim().is_empty() {
            continue;
        }
        match &part.slug {
            Some(slug) => {
                if match_entry(slug, "", scope, refresh_keywords).status == MatchStatus::InDoc {
                    dropped.push(slug.clone());
                } else {
                    kept.push(part.text.clone());
                }
            }
            None => {
                // 分隔線可能是「節次分隔線\n\n節目分隔線」兩塊；各自判斷。
                let blocks: Vec<&str> = part
                    .text
                    .split("\n\n")
                    .filter(|b| !b.trim().is_empty())
                    .filter(|b| {
                        let line = b.trim();
                        let single = b.lines().filter(|l| !l.trim().is_empty()).count() == 1;
                        let key = show_divider_key(line);
                        let present = scope_lines
                            .iter()
                            .any(|l| *l == line || (key.is_some() && show_divider_key(l) == key));
                        if single && present {
                            dropped.push(line.to_string());
                            false
                        } else {
                            true
                        }
                    })
                    .collect();
                if !blocks.is_empty() {
                    kept.push(blocks.join("\n\n"));
                }
            }
        }
    }

    if kept.is_empty() {
        return WriteFilter { text: String::new(), dropped };
    }
    let prelist: Vec<&str> = prelist.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let body = if !prelist.is_empty() && prelist_wanted(doc_text, today, previous) {
        format!("{}\n\n{}", prelist.join("\n"), kept.join("\n\n"))
    } else {
        kept.join("\n\n")
    };
    let header = header.map(str::trim).filter(|h| !h.is_empty());
    let header_needed = header.is_some() && !(days.has_dividers && days.today.is_some());
    let text = match header {
        Some(h) if header_needed => format!("{h}\n{body}"),
        _ => body,
    };
    WriteFilter { text, dropped }
}

#[cfg(test)]
mod write_filter_tests {
    use super::*;

    fn refresh() -> Vec<String> {
        vec!["抓新".to_string(), "抓".to_string()]
    }

    /// 跟 `buildOutputText` 一模一樣的形狀：表頭、標題、空一行、內文、關鍵字（可以是空的）。
    fn entry(slug: &str, title: &str, body: &str, keywords: &str) -> WritePart {
        let text = [format!("{slug} SOT 18:00:00 生活"), title.to_string(), String::new(), body.to_string(), keywords.to_string()]
            .join("\n");
        WritePart { text, slug: Some(slug.to_string()) }
    }

    fn divider(text: &str) -> WritePart {
        WritePart { text: text.to_string(), slug: None }
    }

    fn filter(parts: &[WritePart], doc: &str) -> WriteFilter {
        filter_write_parts(parts, None, doc, "1109", "1108", &refresh())
    }

    const DAY: &str = "==========1109==========\n";

    #[test]
    fn a_hand_typed_divider_for_the_same_hour_counts_as_already_there() {
        // 11/15 17:48：文件裡是同事手打的 ===17===，工具又補了一條 ==== 17 ====。
        let parts = [divider("==== 17 ===="), entry("台南樹壓車1700", "標題", "內文。", "#k")];
        for existing in ["===17===", "==== 17 ====", "=====1700", "＝＝＝17＝＝＝", "=== 17"] {
            let doc = format!("{DAY}{existing}\n別的稿1700 SOT 17:00:00\n");
            let out = filter(&parts, &doc);
            assert!(!out.text.contains("==== 17 ===="), "{existing}: {:?}", out.text);
            assert!(out.text.contains("台南樹壓車1700"), "{existing}");
        }
        // 別的小時、節目名稱不同、日期分隔線都不算同一條。
        for other in ["===16===", "==== 17 關鍵時刻 ====", "==========1109"] {
            let doc = format!("{DAY}{other}\n");
            assert!(filter(&parts, &doc).text.starts_with("==== 17 ===="), "{other}");
        }
        assert_eq!(show_divider_key("=======0900").as_deref(), Some("09|"));
        assert_eq!(show_divider_key("==== 22 關鍵時刻 ====").as_deref(), Some("22|關鍵時刻"));
        assert_eq!(show_divider_key("==========1115"), None, "日期分隔線");
        assert_eq!(show_divider_key("===== 報時 ====="), None);
    }

    #[test]
    fn an_entry_the_other_machine_already_wrote_is_dropped_whole() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲"), entry("合成乙", "標題乙", "內文乙。", "#乙")];
        let doc = format!("{DAY}合成甲 SOT 18:00:00 生活\n標題甲\n\n內文甲。\n#甲");
        let out = filter(&parts, &doc);
        assert_eq!(out.dropped, vec!["合成甲".to_string()]);
        assert!(out.text.contains("合成乙") && out.text.contains("內文乙。"));
        assert!(!out.text.contains("合成甲") && !out.text.contains("內文甲。"), "{:?}", out.text);
    }

    #[test]
    fn a_dropped_entry_without_keywords_leaves_no_orphan_body() {
        // 2026/11/10 08:38～08:40：勿上網的稿沒有關鍵字，內文是單獨一行，以前表頭被濾掉
        // 之後內文會被當成分隔線留下來，單獨寫進文件。
        let parts = [
            entry("沒按鈴爆吵0630", "男子深夜按鈴被拒", "鄰居說男子半夜到處按電鈴。", ""),
            entry("貨車突爆胎0730", "貨車國道爆胎失控", "國道上一輛貨車突然爆胎。", ""),
        ];
        let doc = format!("{DAY}沒按鈴爆吵0630 短sot\n貨車突爆胎0730 短sot\n");
        let out = filter(&parts, &doc);
        assert_eq!(out.text, "", "整則都在文件裡，連內文都不能留下：{:?}", out.text);
        assert_eq!(out.dropped, vec!["沒按鈴爆吵0630".to_string(), "貨車突爆胎0730".to_string()]);
    }

    #[test]
    fn entries_with_keywords_are_filtered_too() {
        // v0.3.12 對有關鍵字的一般稿會算出兩倍條目數、整份放棄過濾。
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲 #乙")];
        let out = filter(&parts, &format!("{DAY}合成甲 SOT 17:55:00 生活"));
        assert_eq!((out.text.as_str(), out.dropped.len()), ("", 1));
    }

    #[test]
    fn nothing_is_dropped_when_the_doc_has_none_of_them() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲"), entry("合成乙", "標題乙", "內文乙。", "")];
        let out = filter(&parts, DAY);
        let expected = format!("{}\n\n{}", parts[0].text, parts[1].text);
        assert_eq!(out.text, expected, "沒有重複就要原樣寫出，跟以前串起來的文字一模一樣");
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn a_marked_or_refresh_line_is_not_treated_as_already_written() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
        // 前面有標記（已剔除）、要求重貼，都不是對方剛寫好的那一筆。
        for doc in [format!("{DAY}(x)合成甲 短sot"), format!("{DAY}(抓新) 合成甲 SOT 17:00:00")] {
            let out = filter(&parts, &doc);
            assert_eq!(out.text, parts[0].text, "{doc}");
            assert!(out.dropped.is_empty());
        }
    }

    #[test]
    fn yesterdays_plain_line_does_not_block_todays_story() {
        // 18:00 的稿隔天早上重播：昨天文件裡同 slug 的乾淨一行，不能讓今天的稿被濾掉。
        let parts = [entry("黃樂蓋身分1800", "標題", "內文。", "#k")];
        let doc = "==========1108==========\n黃樂蓋身分1800 SOT 18:06:30 國\n==========1109==========\n別的稿 SOT 06:00:00\n";
        let out = filter(&parts, doc);
        assert_eq!(out.text, parts[0].text);
        assert!(out.dropped.is_empty());
    }

    #[test]
    fn without_any_date_divider_the_whole_doc_is_searched() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
        let out = filter(&parts, "合成甲 SOT 18:00:00 生活");
        assert_eq!(out.text, "");
    }

    #[test]
    fn a_divider_already_in_todays_section_is_dropped_but_yesterdays_does_not_count() {
        let parts = [divider("==== 18 ===="), entry("合成甲", "標題甲", "內文甲。", "#甲"), divider("==== 19 ====")];
        let doc = "==========1108==========\n==== 19 ====\n==========1109==========\n==== 18 ====\n舊的東西";
        let out = filter(&parts, doc);
        assert_eq!(out.dropped, vec!["==== 18 ====".to_string()]);
        assert!(out.text.ends_with("==== 19 ===="), "昨天的 19 不算，今天的要寫：{:?}", out.text);
        assert!(!out.text.contains("==== 18 ===="));
        assert!(out.text.starts_with("合成甲"));
    }

    #[test]
    fn a_divider_with_a_program_line_is_judged_block_by_block() {
        let parts = [divider("==== 22 ====\n\n==== 22 關鍵時刻 ====")];
        let doc = "==========1109==========\n==== 22 ====\n";
        let out = filter(&parts, doc);
        assert_eq!(out.text, "==== 22 關鍵時刻 ====");
        assert_eq!(out.dropped, vec!["==== 22 ====".to_string()]);
    }

    #[test]
    fn everything_already_there_leaves_nothing_to_write() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
        let out = filter_write_parts(&parts, Some("==========1109=========="), &format!("{DAY}合成甲 SOT"), "1109", "1108", &refresh());
        assert_eq!(out.text, "", "日期標題不會單獨寫");
        assert_eq!(out.dropped, vec!["合成甲".to_string()]);
    }

    #[test]
    fn the_date_header_goes_first_only_while_todays_section_is_missing() {
        let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
        let h = "==========1110==========";
        // 文件裡還沒有今天（1110）的段落：補日期標題，跟內容只隔一個換行。
        let out = filter_write_parts(&parts, Some(h), DAY, "1110", "1109", &refresh());
        assert_eq!(out.text, format!("{h}\n{}", parts[0].text));
        // 另一台已經補過了：不重複補。
        let doc = format!("{DAY}{h}\n別的稿");
        let out = filter_write_parts(&parts, Some(h), &doc, "1110", "1109", &refresh());
        assert_eq!(out.text, parts[0].text);
    }

    #[test]
    fn blank_parts_are_ignored() {
        let parts = [WritePart { text: "  \n".into(), slug: Some("被取消勾選的".into()) }, entry("合成甲", "標題甲", "內文甲。", "")];
        let out = filter(&parts, DAY);
        assert_eq!(out.text, parts[1].text);
        assert!(out.dropped.is_empty());
    }
}

#[cfg(test)]
mod prelist_tests {
    use super::*;

    fn kw() -> Vec<String> {
        crate::config::MarkersConfig::default().refresh_keywords
    }

    fn q<'a>(slug: &'a str, time: &'a str) -> EntryQuery<'a> {
        EntryQuery {
            slug,
            time,
            title: "標題",
            show: "0700",
            range: None,
            divider_position: crate::config::DividerPosition::Before,
        }
    }

    /// 11/13 實際的文件：手打的日期分隔線後面沒有等號，下面是早班預列的 (X) 稿。
    const DOC: &str = "==========1112\n昨天的稿1800 SOT 18:00:00\n\n==========1113\n（X）高雄兩撞車0600\t短sot\n（X）亂搞調味料0630\t短sot\n\n==== 07 ====\n(x)餐廳蹭仁勳0700 短sot 07:02:00\n";

    #[test]
    fn a_date_divider_without_trailing_equals_is_still_a_date_divider() {
        let days = day_sections(DOC, "1113", "1112");
        assert!(days.today.as_deref().unwrap().contains("高雄兩撞車0600"));
        assert!(!days.previous.as_deref().unwrap().contains("高雄兩撞車0600"), "預列稿不能被算成前一天的");
        // 原本的寫法照樣認得；節次分隔線、不像日期的不算。
        assert_eq!(date_divider("＝＝＝＝＝1113＝＝＝＝＝").as_deref(), Some("1113"));
        assert_eq!(date_divider("========0807========").as_deref(), Some("0807"));
        assert_eq!(date_divider("==== 07 ===="), None);
        assert_eq!(date_divider("=====1800"), None);
    }

    #[test]
    fn a_prelisted_x_story_is_written_once_with_x_then_counts_as_handled() {
        let days = day_sections(DOC, "1113", "1112");
        let r = match_in_days(q("高雄兩撞車0600", "07:09:45"), &days, DOC, &kw(), None);
        assert_eq!(r.status, MatchStatus::PreListed);
        // 寫進去之後（07 那節，前面 (X)、有時間），最後一行是它：已處理，不再寫。
        let after = format!("{DOC}\n(X)高雄兩撞車0600 短sot 07:09:45\n危險！未禮讓直行\n");
        let days = day_sections(&after, "1113", "1112");
        let r = match_in_days(q("高雄兩撞車0600", "08:15:00"), &days, &after, &kw(), None);
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn a_prelisted_tel_story_behaves_like_any_other_prelisted_story() {
        // 預列區手打成 (TEL)(X) 也認得是預列；工具寫成 (TEL)(X) 之後一樣算已處理。
        let doc = DOC.replace("（X）亂搞調味料0630", "(TEL)(X)亂搞調味料0630");
        let days = day_sections(&doc, "1113", "1112");
        let r = match_in_days(q("亂搞調味料0630", "07:20:00"), &days, &doc, &kw(), None);
        assert_eq!(r.status, MatchStatus::PreListed);
        let after = format!("{doc}\n(TEL)(X)亂搞調味料0630 SL 07:20:00\n標題\n");
        let days = day_sections(&after, "1113", "1112");
        let r = match_in_days(q("亂搞調味料0630", "08:15:00"), &days, &after, &kw(), None);
        assert_eq!(r.status, MatchStatus::Removed);
    }

    #[test]
    fn only_the_prelist_area_and_only_an_x_prefix_count() {
        let days = day_sections(DOC, "1113", "1112");
        // 節次裡的 (x) 照舊是已剔除。
        let r = match_in_days(q("餐廳蹭仁勳0700", "07:30:00"), &days, DOC, &kw(), None);
        assert_eq!(r.status, MatchStatus::Removed);
        // 預列區裡沒有 (X) 的乾淨行＝已在文件；其他標記照舊已剔除。
        let doc = "==========1113\n高雄兩撞車0600\t短sot\n(勿上網)亂搞調味料0630\t短sot\n==== 07 ====\n";
        let days = day_sections(doc, "1113", "1112");
        assert_eq!(match_in_days(q("高雄兩撞車0600", "07:09:45"), &days, doc, &kw(), None).status, MatchStatus::InDoc);
        assert_eq!(match_in_days(q("亂搞調味料0630", "07:29:07"), &days, doc, &kw(), None).status, MatchStatus::Removed);
    }

    #[test]
    fn the_prelist_goes_in_only_when_todays_section_is_still_empty() {
        let parts = vec![WritePart { text: "(X)高雄兩撞車0600 短sot 07:09:45\n標題".into(), slug: Some("高雄兩撞車0600".into()) }];
        let prelist = vec!["(X)高雄兩撞車0600\t短sot".to_string(), "(X)女亂竄馬路0700\t短sot".to_string()];
        let header = Some("＝＝＝＝＝1113＝＝＝＝＝");
        // 還沒有今天的段落：日期分隔線 → 預列清單 → 內容。
        let doc = "==========1112\n昨天的稿1800\n";
        let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
        assert_eq!(out.text, "＝＝＝＝＝1113＝＝＝＝＝\n(X)高雄兩撞車0600\t短sot\n(X)女亂竄馬路0700\t短sot\n\n(X)高雄兩撞車0600 短sot 07:09:45\n標題");
        // 今天的段落有分隔線但還是空的：一樣補。
        let doc = "==========1112\n昨天的稿1800\n==========1113\n\n";
        let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
        assert!(out.text.starts_with("(X)高雄兩撞車0600\t短sot\n(X)女亂竄馬路0700"), "{}", out.text);
        // 已經有人手補（今天的段落有內容）：不放。
        let out = filter_write_parts_with_prelist(&parts, header, &prelist, DOC, "1113", "1112", &kw());
        assert!(!out.text.contains("女亂竄馬路"), "{}", out.text);
        // 文件完全沒有日期分隔線：不放。
        let out = filter_write_parts_with_prelist(&parts, None, &prelist, "隨便的內容\n", "1113", "1112", &kw());
        assert!(!out.text.contains("女亂竄馬路"));
    }

    #[test]
    fn prelist_x_line_does_not_block_time_correction() {
        let doc = "==========1113\n(X)合成預列0700\t短sot\n==== 07 ====\n(X)合成預列0700 短sot 07:09:45\n標題\n";
        let rows = vec![TimeRow {
            show: "0700".into(),
            slug: "合成預列0700".into(),
            time: "07:10:30".into(),
            nominal: 7 * 3600,
            start: 7 * 3600 - 600,
            end: 8 * 3600,
        }];
        let plan = plan_time_corrections(doc, "1113", &rows, &kw(), 10);
        assert_eq!(plan.corrections.len(), 1, "skips={:?}", plan.skips);
        assert_eq!(plan.corrections[0].old_time, "07:09:45");
        assert_eq!(plan.corrections[0].new_time, "07:10:30");
    }
}

#[cfg(test)]
mod same_show_in_doc_tests {
    use super::*;
    use crate::config::DividerPosition;

    fn kw() -> Vec<String> {
        crate::config::MarkersConfig::default().refresh_keywords
    }

    fn hm(h: i64, m: i64) -> i64 {
        h * 3600 + m * 60
    }

    fn show_range(show: &str, nominal_h: u32, start: i64, end: i64, splits: Vec<i64>) -> ShowRange {
        ShowRange { show: show.into(), nominal: nominal_h * 3600, start, end, splits }
    }

    #[test]
    fn earlier_show_in_doc_line_is_not_same_show_in_doc() {
        let doc = "\
==========1217==========
==== 12 ====
合成重播甲1200 SOT 11:48:15
合成重播甲標題
合成重播乙1200 短sot 13:31:16
合成重播乙標題
==== 15 ====
合成當節丙1500 SOT 15:48:44
合成當節丙標題
";
        let days = day_sections(doc, "1217", "1216");
        let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);

        // 1200 寫過、1500 重播：仍是 InDoc（文稿工具不重寫），但 same_show_in_doc 必須是 false，
        // 避免 [別台寫入] 把 1200 舊稿誤當成 1500 新寫入送去剪輯。
        let q_old1 = EntryQuery {
            slug: "合成重播甲1200",
            time: "15:38:33",
            title: "合成重播甲標題",
            show: "1500",
            range: Some(&r1500),
            divider_position: DividerPosition::Before,
        };
        let res1 = match_in_days(q_old1, &days, doc, &kw(), None);
        assert_eq!(res1.status, MatchStatus::InDoc);
        assert!(!res1.same_show_in_doc);

        let q_old2 = EntryQuery { slug: "合成重播乙1200", time: "15:19:55", ..q_old1 };
        let res2 = match_in_days(q_old2, &days, doc, &kw(), None);
        assert_eq!(res2.status, MatchStatus::InDoc);
        assert!(!res2.same_show_in_doc);

        // 本節次 1500 真正寫入的稿：InDoc 且 same_show_in_doc = true。
        let q_cur = EntryQuery {
            slug: "合成當節丙1500",
            time: "15:48:44",
            title: "合成當節丙標題",
            show: "1500",
            range: Some(&r1500),
            divider_position: DividerPosition::Before,
        };
        let res3 = match_in_days(q_cur, &days, doc, &kw(), None);
        assert_eq!(res3.status, MatchStatus::InDoc);
        assert!(res3.same_show_in_doc);
    }

    #[test]
    fn regrab_written_in_current_show_matches_last_line_as_same_show() {
        let doc = "\
==========1217==========
==== 12 ====
(抓新)合成抓新1200 SOT 11:48:15
==== 15 ====
合成抓新1200 SOT 15:38:33
";
        let days = day_sections(doc, "1217", "1216");
        let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
        let q = EntryQuery {
            slug: "合成抓新1200",
            time: "15:38:33",
            title: "標題",
            show: "1500",
            range: Some(&r1500),
            divider_position: DividerPosition::Before,
        };
        let res = match_in_days(q, &days, doc, &kw(), None);
        assert_eq!(res.status, MatchStatus::InDoc);
        assert!(res.same_show_in_doc);
    }

    #[test]
    fn future_timed_refresh_marker_not_yet_is_not_same_show_in_doc() {
        let doc = "\
==========1217==========
==== 15 ====
(抓18)合成晚點抓1200 SOT 12:10:00
(抓18)合成無時標1200
";
        let days = day_sections(doc, "1217", "1216");
        let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
        for slug in ["合成晚點抓1200", "合成無時標1200"] {
            let q = EntryQuery {
                slug,
                time: "15:20:00",
                title: "標題",
                show: "1500",
                range: Some(&r1500),
                divider_position: DividerPosition::Before,
            };
            let res = match_in_days(q, &days, doc, &kw(), None);
            assert_eq!(res.status, MatchStatus::InDoc);
            assert!(!res.same_show_in_doc, "{slug} 的 (抓18) 還沒到時間，不能算本節別台寫入");
        }
    }

    #[test]
    fn merged_two_hour_show_separates_second_hour_rerun_but_allows_boundary_jitter() {
        let doc = "\
==========1217==========
==== 12 ====
合成併節重播1200 SOT 12:05:00
合成整點微調1200 SOT 12:58:00
";
        let days = day_sections(doc, "1217", "1216");
        let r1200 = show_range("1200", 12, hm(11, 40), hm(13, 55), vec![hm(13, 0)]);

        // 12:05 寫入、13:30 重播（跨段且相距 85 分鐘）→ 非同次寫入
        let q_rerun = EntryQuery {
            slug: "合成併節重播1200",
            time: "13:30:00",
            title: "標題",
            show: "1200",
            range: Some(&r1200),
            divider_position: DividerPosition::Before,
        };
        let r_rerun = match_in_days(q_rerun, &days, doc, &kw(), None);
        assert_eq!(r_rerun.status, MatchStatus::InDoc);
        assert!(!r_rerun.same_show_in_doc);

        // 12:58 寫入、13:01 微調（跨整點但僅差 3 分鐘）→ 仍屬同一次寫入
        let q_jitter = EntryQuery { slug: "合成整點微調1200", time: "13:01:00", ..q_rerun };
        let r_jitter = match_in_days(q_jitter, &days, doc, &kw(), None);
        assert_eq!(r_jitter.status, MatchStatus::InDoc);
        assert!(r_jitter.same_show_in_doc);
    }

    #[test]
    fn cross_midnight_2400_and_untimed_lines_respect_show_boundaries() {
        let doc_before = "\
==========1217==========
==== 12 ====
合成手打舊節
==== 15 ====
合成手打本節
==== 24 ====
合成跨夜2400 SOT 23:58:00
";
        let days = day_sections(doc_before, "1217", "1216");
        let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
        let r2400 = show_range("2400", 0, -hm(0, 5), hm(1, 0), vec![]);

        let q_old = EntryQuery {
            slug: "合成手打舊節",
            time: "15:10:00",
            title: "標題",
            show: "1500",
            range: Some(&r1500),
            divider_position: DividerPosition::Before,
        };
        assert!(!match_in_days(q_old, &days, doc_before, &kw(), None).same_show_in_doc);

        let q_cur = EntryQuery { slug: "合成手打本節", ..q_old };
        assert!(match_in_days(q_cur, &days, doc_before, &kw(), None).same_show_in_doc);

        let q_mid = EntryQuery {
            slug: "合成跨夜2400",
            time: "23:58:30",
            title: "標題",
            show: "2400",
            range: Some(&r2400),
            divider_position: DividerPosition::Before,
        };
        assert!(match_in_days(q_mid, &days, doc_before, &kw(), None).same_show_in_doc);

        // divider_position = After：12 節的分隔線在 12 節稿下方；14 節分隔線下方尚未收尾的是 15 節。
        let doc_after = "\
==========1217==========
合成手打舊節
==== 12 ====
==== 14 ====
合成手打本節
";
        let days_after = day_sections(doc_after, "1217", "1216");
        let q_after_old = EntryQuery { divider_position: DividerPosition::After, ..q_old };
        assert!(!match_in_days(q_after_old, &days_after, doc_after, &kw(), None).same_show_in_doc);
        let q_after_cur = EntryQuery { divider_position: DividerPosition::After, ..q_cur };
        assert!(match_in_days(q_after_cur, &days_after, doc_after, &kw(), None).same_show_in_doc);
    }
}
