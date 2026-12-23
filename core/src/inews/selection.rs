use super::nsml::NsmlStory;
use super::planner::Window;

/// 累積時間比節次開始時間早這麼多以上，是 rundown 裡殘留的舊稿，不處理。
pub const RESIDUAL_SECONDS: i64 = 10 * 60;

/// Rundown 裡判斷截止點和累積時間需要的欄位。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RundownRow {
    pub floated: bool,
    pub page: String,
    pub title: String,
    pub total: u32,
    pub hard: Option<u32>,
    /// v-style 有填：判斷空節次用。
    pub styled: bool,
    /// v-style 本身：判斷長度 0:00 的直進／LIVE 用。
    pub style: String,
}

impl RundownRow {
    pub fn from_story(story: &NsmlStory, floated: bool) -> Self {
        RundownRow {
            floated,
            page: story.page_number().to_string(),
            title: story.title().to_string(),
            total: story.total_seconds(),
            hard: story.hard_time(),
            styled: !story.raw("v-style").trim().is_empty(),
            style: story.raw("v-style").trim().to_string(),
        }
    }
}

/// 照 iNEWS 客戶端的方式算每一列的累積時間（秒，可能超過 86400）；整份無硬時間回傳全部 None。
pub fn compute_cume(rows: &[RundownRow]) -> Vec<Option<i64>> {
    let Some(first) = rows.iter().find_map(|r| r.hard) else {
        return vec![None; rows.len()];
    };
    let mut clock = first as i64;
    let mut seen_hard = false;
    rows.iter()
        .map(|r| {
            if let Some(h) = r.hard {
                clock = h as i64;
                seen_hard = true;
            }
            let cume = clock;
            if seen_hard && !r.floated {
                clock += r.total as i64;
            }
            Some(cume)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutoffRule {
    /// 最後一則標題含預告關鍵字的稿之後，第一個序號以前綴開頭的列。
    AfterPreview,
    /// 找不到上面那個，退回最後一個序號以前綴開頭的列。
    LastPrefixed,
    /// 兩個都找不到（或沒開標記式截止）。
    None,
}

/// 標記式截止點（預設關閉，改用時間判斷避免跨節 rundown 被中間 CM 切斷）。
pub fn find_cutoff(rows: &[RundownRow], preview_keyword: &str, page_prefix: &str) -> (Option<usize>, CutoffRule) {
    let prefix = page_prefix.trim();
    let keyword = preview_keyword.trim();
    if prefix.is_empty() {
        return (None, CutoffRule::None);
    }
    let prefixed = |r: &RundownRow| r.page.trim_start().starts_with(prefix);
    if !keyword.is_empty() {
        if let Some(last_preview) = rows.iter().rposition(|r| r.title.contains(keyword)) {
            if let Some(off) = rows[last_preview + 1..].iter().position(prefixed) {
                return (Some(last_preview + 1 + off), CutoffRule::AfterPreview);
            }
        }
    }
    match rows.iter().rposition(prefixed) {
        Some(i) => (Some(i), CutoffRule::LastPrefixed),
        None => (None, CutoffRule::None),
    }
}

/// 一列在這一節的時間判斷下的結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFate {
    /// 範圍內、已播出：處理。
    Aired,
    /// 範圍內、還沒播到。
    Pending,
    /// 累積時間 ≥ 下一個有效節次的開始時間：預備稿或下一節的事。
    AfterEnd,
    /// 比節次開始時間早 10 分鐘以上：殘留的舊稿。
    Residual,
    /// 算不出累積時間（整份沒有硬時間）。
    NoTime,
    /// 前面有 0:00 直進／LIVE 開始播出，等製作人重設硬時間前暫緩。
    HeldByOpenLive,
    /// 排在「預告」底下、長度 0:00 的稿：只是露臉，真的播出時才處理。
    PreviewTeaser,
}

/// 新規則的「已播出」：累積時間 ≤ 現在、< 下一節開始、非殘留稿（`now == None` 為補掃）。
pub fn is_aired(cume: Option<i64>, now: Option<u32>, window: &Window) -> RowFate {
    let Some(c) = cume else { return RowFate::NoTime };
    let c = window.slot.axis(c);
    if c < window.start() - RESIDUAL_SECONDS {
        RowFate::Residual
    } else if c >= window.end() {
        RowFate::AfterEnd
    } else if now.is_some_and(|n| c > window.slot.axis(n as i64)) {
        RowFate::Pending
    } else {
        RowFate::Aired
    }
}

/// 一節 rundown 要處理哪些列。
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    /// 要處理的列的 index（rundown 順序）。
    pub rows: Vec<usize>,
    pub cume: Vec<Option<i64>>,
    /// 每一列的判斷結果（float 且不收 float 的是 None）。
    pub fates: Vec<Option<RowFate>>,
    /// 標記式截止點（只有開了才有）。
    pub cutoff: Option<usize>,
    pub rule: CutoffRule,
    /// 範圍內但還沒播到的列數。
    pub pending: usize,
    /// 因為前面的直進／LIVE 還沒結束而暫緩的列數。
    pub held: usize,
    /// 沒處理的非 float 列數（還沒播、預備稿、殘留、截止點以下）。
    pub excluded: usize,
}

impl Selection {
    /// 納入的最後一則。
    pub fn last_included(&self) -> Option<usize> {
        self.rows.last().copied()
    }

    /// 納入的最後一則之後、第一則沒納入的非 float 列（範圍的邊界在哪裡）。
    pub fn first_excluded(&self) -> Option<usize> {
        let from = self.last_included().map_or(0, |i| i + 1);
        (from..self.fates.len()).find(|&i| matches!(self.fates[i], Some(f) if f != RowFate::Aired))
            .or_else(|| (0..self.fates.len()).find(|&i| matches!(self.fates[i], Some(f) if f != RowFate::Aired)))
    }
}

/// 節目結尾列：非 float、非稿件列（`!styled`），且標題含獨立字詞 `ENDING`（防 Trending/Pending 誤截）。
pub(super) fn is_ending_row(r: &RundownRow) -> bool {
    if r.floated || r.styled {
        return false;
    }
    let upper = r.title.to_uppercase();
    let bytes = upper.as_bytes();
    let needle = b"ENDING";
    let mut at = 0;
    while let Some(pos) = upper[at..].find("ENDING") {
        let start = at + pos;
        let end = start + needle.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        at = start + 1;
    }
    false
}

/// 標記式截止（預設關閉）的設定：(預告關鍵字, 廣告列序號開頭)。
pub type MarkerCutoff<'a> = Option<(&'a str, &'a str)>;

pub fn select_rows(
    rows: &[RundownRow],
    now: Option<u32>,
    window: &Window,
    include_floated: bool,
    marker: MarkerCutoff,
) -> Selection {
    let (cutoff, rule) = match marker {
        Some((keyword, prefix)) => find_cutoff(rows, keyword, prefix),
        None => (None, CutoffRule::None),
    };
    let cume = compute_cume(rows);
    // ENDING 列以下是備用稿，不算播出（停播時前一節延到整點，避免寫入 ENDING 後備用稿）。
    let ending = rows.iter().position(is_ending_row).map(|i| i + 1);
    let end = match (cutoff, ending) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b).unwrap_or(rows.len()),
    };
    let mut picked = Vec::new();
    let mut fates = vec![None; rows.len()];
    let mut pending = 0;
    let mut excluded = 0;
    for i in 0..rows.len() {
        if rows[i].floated && !include_floated {
            continue;
        }
        let fate = if i >= end { RowFate::AfterEnd } else { is_aired(cume[i], now, window) };
        fates[i] = Some(fate);
        match fate {
            RowFate::Aired => picked.push(i),
            RowFate::Pending => {
                pending += 1;
                excluded += 1;
            }
            _ => excluded += 1,
        }
    }
    Selection { rows: picked, cume, fates, cutoff, rule, pending, held: 0, excluded }
}

/// 現場類樣式（比對前照 `clean::style_key` 正規化）。長度 0:00 的這類列播多久要看現場。
pub const LIVE_STYLES: [&str; 7] = ["LIVE", "直進", "SLIVE", "SL", "DLIVE", "SNG", "連線"];

fn is_open_live(row: &RundownRow) -> bool {
    !row.floated
        && row.total == 0
        && LIVE_STYLES.iter().any(|s| crate::clean::style_key(s) == crate::clean::style_key(&row.style))
}

/// 一次直進暫緩（給決策紀錄用）。
#[derive(Debug, Clone, PartialEq)]
pub struct OpenLiveHold {
    /// 直進那一列。
    pub live: usize,
    pub live_cume: i64,
    /// 暫緩的列。
    pub held: Vec<usize>,
    /// 超過上限仍沒有新的硬時間，已恢復一般判定（`held` 是空的）。
    pub expired: bool,
}

/// 0:00 直進／LIVE 播出後暫緩後續列至下一個硬時間（或 `max_minutes` 逾時）；僅看現在時間（補掃不受影響）。
pub fn hold_after_open_live(
    rows: &[RundownRow],
    sel: &mut Selection,
    now: u32,
    window: &Window,
    max_minutes: u32,
) -> Vec<OpenLiveHold> {
    let n = window.slot.axis(now as i64);
    let reached = |k: usize| sel.cume[k].is_some_and(|c| window.slot.axis(c) <= n);
    let mut holds = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let live_cume = sel.cume[i].map(|c| window.slot.axis(c));
        let (Some(live_cume), Some(RowFate::Aired)) = (live_cume, sel.fates[i]) else {
            i += 1;
            continue;
        };
        if !is_open_live(&rows[i]) {
            i += 1;
            continue;
        }
        let next_hard = (i + 1..rows.len()).find(|&j| rows[j].hard.is_some());
        let end = next_hard.unwrap_or(rows.len());
        if !next_hard.is_some_and(reached) {
            let affected: Vec<usize> = (i + 1..end)
                .filter(|&j| matches!(sel.fates[j], Some(RowFate::Aired | RowFate::Pending)))
                .collect();
            if !affected.is_empty() {
                let expired = n >= live_cume + max_minutes as i64 * 60;
                if !expired {
                    for &j in &affected {
                        sel.fates[j] = Some(RowFate::HeldByOpenLive);
                    }
                }
                holds.push(OpenLiveHold { live: i, live_cume, held: if expired { Vec::new() } else { affected }, expired });
            }
        }
        i = end;
    }
    recount(rows, sel);
    holds
}

/// 改過 `fates` 之後重算納入的列和各種計數。
fn recount(rows: &[RundownRow], sel: &mut Selection) {
    sel.rows = (0..rows.len()).filter(|&j| sel.fates[j] == Some(RowFate::Aired)).collect();
    sel.pending = sel.fates.iter().filter(|f| **f == Some(RowFate::Pending)).count();
    sel.held = sel.fates.iter().filter(|f| **f == Some(RowFate::HeldByOpenLive)).count();
    sel.excluded = sel.fates.iter().filter(|f| matches!(f, Some(f) if *f != RowFate::Aired)).count();
}

/// 預告區 0:00 露臉稿暫緩為 `PreviewTeaser`（「不預告」除外），避免在真正播出前被提前寫入；到廣告、下一預告、有長度新聞稿或有硬時間片頭即止。
/// 含空白樣式但 slug 以時間標結尾（`blank_style_timecode_pass` 會放行）的 0:00 露臉稿。
pub fn hold_preview_teasers(rows: &[RundownRow], sel: &mut Selection, keyword: &str, page_prefix: &str) -> Vec<usize> {
    let keyword = keyword.trim();
    let prefix = page_prefix.trim();
    if keyword.is_empty() || prefix.is_empty() {
        return Vec::new();
    }
    let negated = format!("不{keyword}");
    let is_preview = |r: &RundownRow| r.title.contains(keyword) && !r.title.contains(&negated);
    let is_story = |r: &RundownRow| r.styled || crate::clean::slug_timecode(&r.title).is_some();
    let mut held = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if !is_preview(&rows[i]) {
            i += 1;
            continue;
        }
        let ends = |r: &RundownRow| {
            r.page.trim_start().starts_with(prefix)
                || is_preview(r)
                || (is_story(r) && r.total > 0)
                || (!is_story(r) && r.hard.is_some())
        };
        let mut j = i + 1;
        while j < rows.len() && !ends(&rows[j]) {
            if is_story(&rows[j]) && rows[j].total == 0 && matches!(sel.fates[j], Some(RowFate::Aired | RowFate::Pending)) {
                sel.fates[j] = Some(RowFate::PreviewTeaser);
                held.push(j);
            }
            j += 1;
        }
        i = j;
    }
    if !held.is_empty() {
        recount(rows, sel);
    }
    held
}

/// 定時複查容許的時間誤差（秒）：稿件撰稿時間（或無序號稿的修改時間）晚於節次結束超過此值，
/// 視為節次播完後才在舊稿單新建／借稿編修的草稿，不當作補掃漏抓的已播出稿。
pub const RECHECK_POST_END_GRACE_SECS: i64 = 5 * 60;

/// 定時複查判定應略過（非真實播出稿）的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecheckSkip {
    /// 撰稿時間（create-date）晚於該節次結束時間＋容許誤差：物理上不可能在該節次播出。
    CreatedAfterEnd { create_unix: i64 },
    /// 無序號（page-number 空白）且修改時間（modify-date）晚於節次結束＋容許誤差：事後借舊稿單編修的草稿。
    UnpagedModifiedAfterEnd { modify_unix: i64 },
}

/// 判斷定時複查掃到的新稿是否為節次結束後才出現在舊稿單裡的未播草稿。
/// `window_end_unix` 為該節次結束時間的 Unix 秒數；缺少時間欄位時回傳 `None`（不誤擋）。
pub fn recheck_skip_reason(story: &NsmlStory, window_end_unix: i64) -> Option<RecheckSkip> {
    let cutoff = window_end_unix + RECHECK_POST_END_GRACE_SECS;
    if let Ok(create_unix) = story.raw("create-date").trim().parse::<i64>() {
        if create_unix > cutoff {
            return Some(RecheckSkip::CreatedAfterEnd { create_unix });
        }
    }
    if story.page_number().trim().is_empty() {
        if let Ok(modify_unix) = story.raw("modify-date").trim().parse::<i64>() {
            if modify_unix > cutoff {
                return Some(RecheckSkip::UnpagedModifiedAfterEnd { modify_unix });
            }
        }
    }
    None
}
