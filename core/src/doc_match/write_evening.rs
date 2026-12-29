use super::everyday::match_entry;
use super::sections::{day_sections, prelist_wanted, show_divider_key};
use super::MatchStatus;
use crate::text_fold::fold_whitespace;
use once_cell::sync::Lazy;
use regex::Regex;

static BRACKET_TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^()]*\)|【[^【】]*】").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub enum EveningStatus {
    /// In the day's section and online (uploaded codes like YH / 00 / UP / **).
    Hit,
    /// In the day's section, but a bracketed tag or configured marker means not online.
    NoOnline,
    /// In the day's section, but nothing precedes the slug (unclaimed / not uploaded yet).
    Unclaimed,
    /// Not in the day's section at all.
    NotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EveningMatch {
    pub status: EveningStatus,
    pub matched_line: Option<String>,
}

/// Whether a normalized prefix holds a bracketed tag like `(YT)` or `【勿上網】`.
fn has_bracket_tag(prefix: &str) -> bool {
    BRACKET_TAG_RE.is_match(prefix)
}

/// Find `needle` in a normalized evening doc line, ignoring false prefix collisions before digits.
fn find_evening_slug(hay: &str, needle: &str) -> Option<usize> {
    hay.match_indices(needle).find_map(|(idx, _)| {
        let after = &hay[idx + needle.len()..];
        let followed_by_digit = after.chars().next().is_some_and(|c| c.is_ascii_digit());
        (!followed_by_digit).then_some(idx)
    })
}

/// Classify one evening-rundown slug against one day's section (last matching line wins).
pub fn match_evening(slug: &str, section_text: &str, no_online_markers: &[String]) -> EveningMatch {
    let needle = fold_whitespace(slug);
    let miss = EveningMatch { status: EveningStatus::NotFound, matched_line: None };
    if needle.is_empty() {
        return miss;
    }
    let markers: Vec<String> = no_online_markers
        .iter()
        .map(|m| fold_whitespace(m))
        .filter(|m| !m.is_empty())
        .collect();

    let mut result = None;
    for line in section_text.lines() {
        let hay = fold_whitespace(line);
        if let Some(idx) = find_evening_slug(&hay, &needle) {
            let prefix = &hay[..idx];
            let status = if prefix.trim().is_empty() {
                EveningStatus::Unclaimed
            } else if has_bracket_tag(prefix) || markers.iter().any(|m| prefix.contains(m.as_str())) {
                EveningStatus::NoOnline
            } else {
                EveningStatus::Hit
            };
            result = Some(EveningMatch { status, matched_line: Some(line.trim().to_string()) });
        }
    }
    result.unwrap_or(miss)
}

/// 逐則傳入的寫入項目（稿件帶 `slug`、分隔線為 None）；分開傳入可避免空行切塊把單行內文誤當分隔線。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WritePart {
    pub text: String,
    /// 稿件的 slug；分隔線沒有。
    #[serde(default)]
    pub slug: Option<String>,
}

/// 寫前過濾結果（僅留尚未出現在今天段落的項目與分隔線）。
#[derive(Debug, Clone, PartialEq)]
pub struct WriteFilter {
    pub text: String,
    pub dropped: Vec<String>,
    /// 僅含被濾掉的「稿件」slug（不含分隔線），供前端顯示略過提示與事件追蹤。
    pub dropped_slugs: Vec<String>,
    /// 被濾掉的「稿件」在傳入 `parts` 中的索引（不含分隔線），供後端對齊 `event_metas`。
    pub dropped_indices: Vec<usize>,
}

/// 只比對今天段落，濾除已存在於文件（`InDoc`）的稿件與重複分隔線；`header` 僅在今天段落尚缺且仍有內容時補上。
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

/// `filter_write_parts`，另外帶預列清單（`(X)slug<Tab>樣式`）：今天段落尚空才插入日期分隔線與內容之間。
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
    let mut dropped_slugs = Vec::new();
    let mut dropped_indices = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        if part.text.trim().is_empty() {
            continue;
        }
        match &part.slug {
            Some(slug) => {
                if match_entry(slug, "", scope, refresh_keywords).status == MatchStatus::InDoc {
                    dropped.push(slug.clone());
                    dropped_slugs.push(slug.clone());
                    dropped_indices.push(idx);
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
        return WriteFilter { text: String::new(), dropped, dropped_slugs, dropped_indices };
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
    WriteFilter { text, dropped, dropped_slugs, dropped_indices }
}
