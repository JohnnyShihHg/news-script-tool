//! 給剪輯工具用的每節 rundown 資料（`rundown\YYYYMMDD.json`）：每則稿的 slug、樣式、
//! 帶長，以及從製作區字卡讀出來的標題字卡、記者署名、雙框、地點。
//!
//! 這裡全部是不碰網路、不碰檔案的純函式，才能在 `cargo test -p news-script-core` 裡
//! 完整測到。讀寫檔案在 app 端（`app/src-tauri/src/inews.rs`）。

use crate::inews::{taipei_ymdhms, ListEntry, NsmlStory};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `[BAR]`、`[BAR_大]`、`[BAR_最新大]`、`[bar_最新大]`……
static BAR_CUE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^\[bar(?:_[^\]]*)?\]").unwrap());
/// `[SUPER右]`、`[SUPER大]`（後面可以再接 `_xxx`）。
static SUPER_CUE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^\[super[右大][^\]]*\]").unwrap());

/// 署名裡要有這些詞才算記者署名（`推播記者 合成甲`、`推播 合成乙`、`記者 王小明`）。
const CREDIT_WORDS: [&str; 2] = ["記者", "推播"];

/// 從稿頭內文／製作區讀出來的東西。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptInfo {
    /// 每一張標題字卡的 `T2`，照出現順序，重複的只留第一個。
    pub bars: Vec<String>,
    /// `[SUPER右]`／`[SUPER大]` 後面含「記者」或「推播」的 `T1`；沒有就是空字串。
    pub credit: String,
    /// 有 `[雙框` 字卡。
    pub dual: bool,
    /// `[地點` 字卡後面的 `T1`。
    pub location: String,
}

/// `T1合成主播` → `合成主播`。不分大小寫（`t2`），標籤後面的空白不算。
fn tag_text<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let head = line.get(..tag.len())?;
    head.eq_ignore_ascii_case(tag).then(|| line[tag.len()..].trim())
}

/// 讀稿的每一行（匯出檔分隔線以下，字卡已展開成 `[< ... >]`）。
///
/// 字卡的範圍是 cue 行（`[BAR_大]`）之後，到空行、下一個 cue 行或 `>]` 為止。
pub fn parse_script<S: AsRef<str>>(lines: &[S]) -> ScriptInfo {
    let lines: Vec<&str> = lines.iter().map(|l| l.as_ref().trim()).collect();
    let mut info = ScriptInfo { dual: lines.iter().any(|l| l.contains("[雙框")), ..Default::default() };
    for (i, cue) in lines.iter().enumerate() {
        let is_bar = BAR_CUE.is_match(cue);
        let is_super = SUPER_CUE.is_match(cue);
        let is_location = cue.starts_with("[地點");
        if !(is_bar || is_super || is_location) {
            continue;
        }
        // 跳過 cue 與內容之間的前導空行（真實稿常見 `[BAR_大]\n\nT2…`），但遇到下一張 `[...]` 或 `>]` 仍立即結束。
        let block = lines[i + 1..]
            .iter()
            .skip_while(|l| l.is_empty())
            .take_while(|l| !l.is_empty() && !l.starts_with('[') && **l != ">]");
        if is_bar {
            for t2 in block.clone().filter_map(|l| tag_text(l, "T2")).filter(|t| !t.is_empty()) {
                if !info.bars.iter().any(|b| b == t2) {
                    info.bars.push(t2.to_string());
                }
            }
        }
        if is_super && info.credit.is_empty() {
            if let Some(t1) = block.clone().filter_map(|l| tag_text(l, "T1")).find(|t| CREDIT_WORDS.iter().any(|w| t.contains(w))) {
                info.credit = t1.to_string();
            }
        }
        if is_location && info.location.is_empty() {
            if let Some(t1) = block.filter_map(|l| tag_text(l, "T1")).find(|t| !t.is_empty()) {
                info.location = t1.to_string();
            }
        }
    }
    info
}

/// 檔案裡的一則稿。欄位順序就是 JSON 的順序。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RundownStory {
    pub slug: String,
    /// iNEWS 稿件 ID 跨修改不變的前兩段（`0000ABCD:00001234`）；LIST 讀不到就是空字串。
    pub id: String,
    pub style: String,
    /// 帶長（`tape-time`）的秒數，空的當 0。
    pub tape_seconds: u32,
    pub bars: Vec<String>,
    pub credit: String,
    pub dual: bool,
    pub location: String,
    /// 工具看到這則稿的第幾個版本：第一次看到是 1，之後內容每變一次加 1。iNEWS 本身
    /// 沒有版本號，不是 iNEWS 的修改次數。
    pub version: u32,
    /// `modify-date`（iNEWS 的最後修改時間），台北時間 `yyyy-mm-dd HH:MM:SS`。
    pub updated: String,
    /// `video-id`（影像編號，例 `20261220-308-X5`），供剪輯端在樣式空白時比照文稿規則以尾碼推斷樣式。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub video_id: String,
}

/// Unix 秒 → 台北時間 `yyyy-mm-dd HH:MM:SS`。空的或不是數字回空字串。
pub fn format_stamp(value: &str) -> String {
    let Ok(unix) = value.trim().parse::<i64>() else {
        return String::new();
    };
    let (y, m, d, hh, mm, ss) = taipei_ymdhms(unix);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
}

/// 一列 rundown → 檔案裡的一則稿。節目結構列（序號以 `=` 開頭的廣告列、分隔列）和
/// 沒有 slug 的列回 None。版本號由 `RundownDay::merge` 填。
pub fn story_record(entry: &ListEntry, story: &NsmlStory) -> Option<RundownStory> {
    let slug = story.title().trim();
    if slug.is_empty() || story.page_number().trim_start().starts_with('=') {
        return None;
    }
    let script = parse_script(&story.body_lines);
    Some(RundownStory {
        slug: slug.to_string(),
        id: entry.story_key(),
        style: story.raw("v-style").trim().to_string(),
        tape_seconds: story.raw("tape-time").trim().parse().unwrap_or(0),
        bars: script.bars,
        credit: script.credit,
        dual: script.dual,
        location: script.location,
        version: 0,
        updated: format_stamp(story.raw("modify-date")),
        video_id: story.raw("video-id").trim().to_string(),
    })
}

/// 一個播出日的檔案。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RundownDay {
    /// `2026-11-01`
    pub date: String,
    /// 節次資料夾名稱（`1000`）→ 稿件，第一次看到的順序。
    pub shows: BTreeMap<String, Vec<RundownStory>>,
}

impl RundownDay {
    pub fn new(date: &str) -> Self {
        RundownDay { date: date.to_string(), shows: BTreeMap::new() }
    }

    /// 把這一輪讀到的一節併進去。同一節同 slug 只留最新的一份（原位置覆蓋）；這一輪
    /// 沒看到的舊稿留著（播完被抽掉的稿剪輯工具還要用）。內容有變版本加 1，沒變不動，
    /// 所以每一輪重複寫同樣的內容不會讓版本一直增加。
    pub fn merge(&mut self, show: &str, incoming: Vec<RundownStory>) {
        // 同一輪裡 slug 重複的，後面的蓋掉前面的。
        let mut latest: Vec<RundownStory> = Vec::new();
        for s in incoming {
            match latest.iter_mut().find(|o| o.slug == s.slug) {
                Some(o) => *o = s,
                None => latest.push(s),
            }
        }
        let stories = self.shows.entry(show.to_string()).or_default();
        for mut s in latest {
            match stories.iter_mut().find(|o| o.slug == s.slug) {
                Some(old) => {
                    let same = RundownStory { version: old.version, ..s.clone() } == *old;
                    s.version = old.version.max(1) + u32::from(!same);
                    *old = s;
                }
                None => {
                    s.version = 1;
                    stories.push(s);
                }
            }
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[path = "../tests/unit/rundown.rs"]
mod tests;
