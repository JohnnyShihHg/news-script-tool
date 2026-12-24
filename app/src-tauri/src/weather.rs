//! 抓中央氣象署公開 `W01_Data.js`（頁面的 `#f-1` 由前端從此腳本組出），補入 0722 / 0822 氣象稿內文。

use chrono::{FixedOffset, Utc};
use news_script_core::model::{NewsEntry, Outcome};
use regex::Regex;
use std::time::Duration;

const CWA_W01: &str = "https://www.cwa.gov.tw/Data/js/fcst/W01_Data.js";

/// 僅補入約定的氣象時段（須含時段與「氣象」，不可僅憑主播名）。
const WEATHER_SLOTS: [&str; 2] = ["0722", "0822"];

/// (時段, 順位)：同一個時段裡「淑麗」優先。
fn weather_rank(slug: &str) -> Option<(&'static str, u8)> {
    let compact: String = slug.chars().filter(|c| !c.is_whitespace()).collect();
    let slot = WEATHER_SLOTS.into_iter().find(|s| compact.contains(s))?;
    if !compact.contains("氣象") {
        return None;
    }
    Some((slot, if compact.contains("淑麗") { 1 } else { 2 }))
}

/// Extract string elements from a JavaScript array (or `new Array(...)`) without
/// executing the remote script. W01 is made of strings; unknown syntax fails closed.
fn js_strings(source: &str, name: &str) -> Result<Vec<String>, String> {
    let assignment = Regex::new(&format!(
        r"\b{}\s*=\s*(?:new\s+Array\s*)?",
        regex::escape(name)
    ))
    .map_err(|e| e.to_string())?;
    let found = assignment
        .find(source)
        .ok_or_else(|| format!("找不到 {name}"))?;
    let mut chars = source[found.end()..].chars().peekable();
    let opening = chars.next().ok_or_else(|| format!("{name} 沒有內容"))?;
    let closing = match opening {
        '[' => ']',
        '(' => ')',
        _ => return Err(format!("{name} 不是可讀的陣列")),
    };
    let mut result = Vec::new();
    loop {
        while matches!(chars.peek(), Some(c) if c.is_whitespace() || *c == ',') {
            chars.next();
        }
        let Some(next) = chars.next() else {
            return Err(format!("{name} 未完整結束"));
        };
        if next == closing {
            break;
        }
        if next != '\'' && next != '"' {
            return Err(format!("{name} 含非文字資料"));
        }
        let quote = next;
        let mut value = String::new();
        loop {
            let c = chars.next().ok_or_else(|| format!("{name} 引號未結束"))?;
            if c == quote {
                break;
            }
            if c == '\\' {
                let escaped = chars
                    .next()
                    .ok_or_else(|| format!("{name} 跳脫字元不完整"))?;
                match escaped {
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    'u' => {
                        let hex: String = (0..4)
                            .map(|_| chars.next())
                            .collect::<Option<String>>()
                            .ok_or_else(|| format!("{name} Unicode 跳脫不完整"))?;
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| format!("{name} Unicode 跳脫錯誤"))?;
                        value.push(
                            char::from_u32(code)
                                .ok_or_else(|| format!("{name} Unicode 字元錯誤"))?,
                        );
                    }
                    other => value.push(other),
                }
            } else {
                value.push(c);
            }
        }
        result.push(value);
    }
    Ok(result)
}

fn plain_text(html: &str) -> String {
    let tags = Regex::new(r"<[^>]*>").unwrap();
    let no_tags = tags.replace_all(html, "");
    no_tags
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

#[derive(Debug, PartialEq)]
struct Outlook {
    date: String, // YYYY-MM-DD, checked against the iNews 修改時間
    body: String,
}

fn parse_outlook(script: &str) -> Result<Outlook, String> {
    let time = js_strings(script, "W01_TIME")?.join(" ");
    let date_re = Regex::new(r"(\d{2,3})年\s*(\d{1,2})月\s*(\d{1,2})日").unwrap();
    let time_text = plain_text(&time);
    let cap = date_re
        .captures(&time_text)
        .ok_or("氣象署資料缺少發布日期")?;
    let year = cap[1].parse::<u32>().map_err(|_| "發布年份錯誤")? + 1911;
    let month = cap[2].parse::<u32>().map_err(|_| "發布月份錯誤")?;
    let day = cap[3].parse::<u32>().map_err(|_| "發布日期錯誤")?;
    let date = format!("{year:04}-{month:02}-{day:02}");
    let contents = js_strings(script, "W01_Content")?;
    // 僅收當日且唯一的「今、明／今(日)」段落（排除海上濃霧與明晚版）。
    let today_re = Regex::new(r"^今\s*[（(]\s*(\d{1,2})\s*日?\s*[)）]\s*日?").unwrap();
    let candidates: Vec<String> = contents
        .into_iter()
        .map(|s| plain_text(&s))
        .filter(|s| {
            s.starts_with("今、明")
                || s.starts_with("今，明")
                || s.starts_with("今,明")
                || today_re
                    .captures(s)
                    .and_then(|c| c[1].parse::<u32>().ok())
                    .is_some_and(|d| d == day)
        })
        .collect();
    if candidates.len() != 1 {
        return Err(format!(
            "氣象署今、明段落找到 {} 則，無法安全選取",
            candidates.len()
        ));
    }
    Ok(Outlook {
        date,
        body: candidates.into_iter().next().unwrap(),
    })
}

fn modified_date(entry: &NewsEntry) -> Option<String> {
    let text = entry.header.get("修改時間")?;
    let cap = Regex::new(r"^(\d{4})/(\d{1,2})/(\d{1,2})\b")
        .unwrap()
        .captures(text)?;
    let year = cap[1].parse::<u32>().ok()?;
    let month = cap[2].parse::<u32>().ok()?;
    let day = cap[3].parse::<u32>().ok()?;
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn apply_outlook(entry: &mut NewsEntry, response: &Result<Outlook, String>, today: &str) {
    if !entry.body.trim().is_empty() {
        entry
            .warnings
            .push("未補入氣象署內文：稿件已有內文，不覆蓋".to_string());
        return;
    }
    if entry.title.trim().is_empty() {
        entry
            .warnings
            .push("未補入氣象署內文：稿件沒有標題，留待人工審查".to_string());
        return;
    }
    match response {
        Ok(outlook) if outlook.date != today => entry.warnings.push(format!(
            "未補入氣象署內文：網站發布日期 {} 不是台灣今天 {today}",
            outlook.date
        )),
        Ok(outlook) => match modified_date(entry) {
            Some(date) if date == outlook.date => {
                entry.body = outlook.body.clone();
                // 留著「無內文也寫入」記號，交給 `pass_weather_without_body` 移到通過後再拿掉。
                entry.warnings.retain(|w| w != "找到標題但無稿頭內文，需人工補稿");
                entry.warnings.push(format!(
                    "已用中央氣象署 {date} 的天氣概況補入內文並自動寫入，有問題請在文件裡改"
                ));
            }
            Some(date) => entry.warnings.push(format!(
                "未補入氣象署內文：稿件修改日期 {date} 與網站發布日期 {} 不同",
                outlook.date
            )),
            None => entry
                .warnings
                .push("未補入氣象署內文：稿件沒有可確認的修改日期".to_string()),
        },
        Err(reason) => entry.warnings.push(format!("未補入氣象署內文：{reason}")),
    }
}

/// 每個時段各挑一則，各補各的。
fn select_targets(manual: &[Outcome]) -> Vec<Result<usize, Vec<usize>>> {
    WEATHER_SLOTS
        .into_iter()
        .filter_map(|slot| select_target(manual, slot).transpose())
        .collect()
}

fn select_target(manual: &[Outcome], slot: &str) -> Result<Option<usize>, Vec<usize>> {
    let ranked: Vec<(usize, u8)> = manual
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            if let Outcome::NeedsManualContent(e) = o {
                if !e.body.trim().is_empty() || e.title.trim().is_empty() {
                    return None;
                }
                weather_rank(&e.slug).filter(|(s, _)| *s == slot).map(|(_, rank)| (i, rank))
            } else {
                None
            }
        })
        .collect();
    let Some(best_rank) = ranked.iter().map(|(_, rank)| *rank).min() else {
        return Ok(None);
    };
    let winners: Vec<usize> = ranked
        .into_iter()
        .filter(|(_, rank)| *rank == best_rank)
        .map(|(i, _)| i)
        .collect();
    if winners.len() == 1 {
        Ok(Some(winners[0]))
    } else {
        Err(winners)
    }
}

/// Preserve the original outcome and body if data is unavailable or dated differently.
pub async fn fill_manual_weather(manual: &mut [Outcome]) {
    // A 1st-ranked item wins over a substitute's 2nd-ranked item if both happen
    // to be in one export. An equally ranked tie is ambiguous: never fill both.
    let mut targets = Vec::new();
    for pick in select_targets(manual) {
        match pick {
            Ok(i) => targets.push(i),
            Err(ties) => {
                for i in ties {
                    if let Outcome::NeedsManualContent(entry) = &mut manual[i] {
                        entry
                            .warnings
                            .push("未補入氣象署內文：同順位氣象稿超過一則，請人工選擇".to_string());
                    }
                }
            }
        }
    }
    if targets.is_empty() {
        return;
    }

    let response = async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|e| e.to_string())?;
        let fresh_url = format!("{CWA_W01}?t={}", Utc::now().timestamp());
        let script = client
            .get(fresh_url)
            .header(
                reqwest::header::CACHE_CONTROL,
                "no-cache, no-store, max-age=0",
            )
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .text()
            .await
            .map_err(|e| e.to_string())?;
        parse_outlook(&script)
    }
    .await;

    let taipei = FixedOffset::east_opt(8 * 3600).unwrap();
    let today = Utc::now()
        .with_timezone(&taipei)
        .format("%Y-%m-%d")
        .to_string();
    for i in targets {
        if let Outcome::NeedsManualContent(entry) = &mut manual[i] {
            apply_outlook(entry, &response, &today);
        }
    }
}

#[cfg(test)]
#[path = "tests/weather_tests.rs"]
mod tests;
