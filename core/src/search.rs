//! 搜尋用的本地紀錄（v0.3.15）。
//!
//! 剪輯工具讀的 `rundown\YYYYMMDD.json` 格式不動：播出時間會跟著編輯調整排播一直變，
//! 剪輯工具要自己判斷，不能拿這裡的時間。所以搜尋另外存一份，放在
//! `search\YYYYMMDD\`：
//!
//! - `index.json`：節次 → 稿件（slug、iNEWS 稿件 ID、版本、樣式、播出時間、修改時間），
//!   每一輪自動刷新整份重寫，很小。
//! - `stories\<ID>_<版本>.nsml`：每個版本的稿件原文，第一次看到這個版本才寫一次。
//!   點搜尋結果載入成卡片時直接讀這裡，不用再連 iNEWS。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use crate::text_fold::fold_lower_ws;

/// 索引裡的一則稿。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchEntry {
    pub slug: String,
    /// iNEWS 稿件 ID 跨修改不變的前兩段（`0000ABCD:00001234`）。
    pub id: String,
    /// iNEWS 稿件 ID 的第三段（修改時間戳）：稿件一改就變。原文檔名用它。
    pub version: String,
    pub style: String,
    /// 播出時間：照 rundown 算出來的累積時間 `HH:MM:SS`；算不出來是空字串。
    pub air_time: String,
    /// iNEWS 的最後修改時間 `yyyy-mm-dd HH:MM:SS`。
    pub updated: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchDay {
    pub date: String,
    /// 節次資料夾名稱 → 稿件，第一次看到的順序。
    pub shows: BTreeMap<String, Vec<SearchEntry>>,
}

impl SearchDay {
    /// 把這一輪讀到的一節併進去。同一則稿（先認 ID，沒有 ID 認 slug）用這一輪的內容
    /// 覆蓋；這一輪算不出播出時間就沿用上次的。這一輪沒看到的舊稿留著（播完被抽掉的
    /// 也還搜得到）。
    pub fn merge(&mut self, show: &str, incoming: Vec<SearchEntry>) {
        let stories = self.shows.entry(show.to_string()).or_default();
        for mut s in incoming {
            let same = |o: &SearchEntry| if s.id.is_empty() { o.slug == s.slug } else { o.id == s.id };
            match stories.iter_mut().find(|o| same(o)) {
                Some(old) => {
                    if s.air_time.is_empty() {
                        s.air_time = old.air_time.clone();
                    }
                    *old = s;
                }
                None => stories.push(s),
            }
        }
    }

    /// 補進 rundown 檔裡有、搜尋紀錄沒有的稿（無播出時間/版本，僅記憶體合併，不改檔案）。
    pub fn fill_from_rundown(&mut self, rundown: &crate::rundown::RundownDay) {
        for (show, stories) in &rundown.shows {
            let list = self.shows.entry(show.clone()).or_default();
            for s in stories {
                let known = list.iter().any(|o| if s.id.is_empty() { o.slug == s.slug } else { o.id == s.id });
                if !known {
                    list.push(SearchEntry {
                        slug: s.slug.clone(),
                        id: s.id.clone(),
                        version: String::new(),
                        style: s.style.clone(),
                        air_time: String::new(),
                        updated: s.updated.clone(),
                    });
                }
            }
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

/// 晚報用（v0.3.30）：這一天播出時間落在 `from`～`to`（`HH:MM`，兩端都算）的稿，照播出時間
/// 排。同一節同 slug（搬過位置、換過 ID）只取 iNEWS 修改時間最新的一筆，跟搜尋一致。沒有
/// 播出時間的不算。
/// 播出時間（`HH:MM:SS`）是不是在晚報時段 `from`～`to`（`HH:MM`，兩端都算，只看到分）。
/// 本地紀錄和直接讀 iNEWS 兩條路共用這一條（v0.3.50）。
pub fn air_time_in_window(air_time: &str, from: &str, to: &str) -> bool {
    let minute = air_time.get(..5).unwrap_or("");
    minute.len() == 5 && minute >= from && minute <= to
}

pub fn stories_in_window(day: &SearchDay, from: &str, to: &str) -> Vec<(String, SearchEntry)> {
    stories_in_window_for_show(day, from, to, None)
}

/// 晚報用：限制只掃 `show` 節次（例 `"1800"`），避免前一節未播出的預備稿累積時間溢進晚報時段。
pub fn stories_in_window_for_show(
    day: &SearchDay,
    from: &str,
    to: &str,
    show: Option<&str>,
) -> Vec<(String, SearchEntry)> {
    let target = show.map(str::trim).filter(|s| !s.is_empty());
    let mut out: Vec<(String, SearchEntry)> = Vec::new();
    for (cur_show, stories) in &day.shows {
        if let Some(wanted) = target {
            if cur_show != wanted {
                continue;
            }
        }
        for s in stories {
            if !air_time_in_window(&s.air_time, from, to) {
                continue;
            }
            let key = crate::text_fold::fold_lower_ws(&s.slug);
            // 只在同一個時段窗內比最新版本，避免窗外重存（例如 19:45）把窗內已播（18:45）的版本吃掉。
            let newer = stories.iter().any(|o| {
                air_time_in_window(&o.air_time, from, to)
                    && crate::text_fold::fold_lower_ws(&o.slug) == key
                    && o.updated > s.updated
            });
            let dup = out
                .iter()
                .any(|(sh, o)| sh == cur_show && crate::text_fold::fold_lower_ws(&o.slug) == key);
            if !newer && !dup {
                out.push((cur_show.clone(), s.clone()));
            }
        }
    }
    out.sort_by(|a, b| a.1.air_time.cmp(&b.1.air_time));
    out
}

/// 稿件原文的檔名：`<ID>_<版本>.nsml`，ID 裡的 `:` 換成 `_`。ID 或版本是空的回 None
/// （認不出是哪個版本，就不存，載入時改連 iNEWS）。只留英數字和 `_`，避免怪字元。
pub fn story_file_name(id: &str, version: &str) -> Option<String> {
    let clean = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
    let parts: Vec<String> = id.split(':').map(clean).filter(|p| !p.is_empty()).collect();
    let version = clean(version);
    (!parts.is_empty() && !version.is_empty()).then(|| format!("{}_{version}.nsml", parts.join("_")))
}

/// 一筆搜尋結果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlugHit {
    pub show: String,
    pub slug: String,
    pub id: String,
    pub version: String,
    pub style: String,
    pub air_time: String,
    pub updated: String,
}

/// 在當天的索引裡找 slug：全形半形、大小寫不分，空白分開的每個關鍵字都要出現（AND）。
/// `show_order` 決定節次的排列（播出日 02:00 分界時，0100 排在 2300 後面）；同一節裡照
/// 第一次看到的順序。空的查詢回空的結果。
pub fn search_slugs(day: &SearchDay, query: &str, show_order: impl Fn(&str) -> i64) -> Vec<SlugHit> {
    let terms: Vec<String> = crate::text_fold::fold_lower_ws(query).split(' ').filter(|t| !t.is_empty()).map(str::to_string).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut shows: Vec<(&String, &Vec<SearchEntry>)> = day.shows.iter().collect();
    shows.sort_by_key(|(name, _)| (show_order(name), (*name).clone()));
    let terms = &terms;
    shows
        .into_iter()
        .flat_map(|(show, stories)| {
            // 同一節同 slug 只留 iNEWS 修改時間最新的一筆，與 rundown 檔一致（不刪紀錄與原文）。
            let latest = |s: &SearchEntry| {
                let key = crate::text_fold::fold_lower_ws(&s.slug);
                !stories.iter().any(|o| crate::text_fold::fold_lower_ws(&o.slug) == key && o.updated > s.updated)
                    && stories.iter().rposition(|o| crate::text_fold::fold_lower_ws(&o.slug) == key && o.updated == s.updated)
                        == stories.iter().position(|o| std::ptr::eq(o, s))
            };
            stories.iter().filter(move |s| latest(s)).filter_map(move |s| {
                let hay = crate::text_fold::fold_lower_ws(&s.slug);
                terms.iter().all(|t| hay.contains(t.as_str())).then(|| SlugHit {
                    show: show.clone(),
                    slug: s.slug.clone(),
                    id: s.id.clone(),
                    version: s.version.clone(),
                    style: s.style.clone(),
                    air_time: s.air_time.clone(),
                    updated: s.updated.clone(),
                })
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/search.rs"]
mod tests;
