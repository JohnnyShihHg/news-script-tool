use crate::model::Header;
use once_cell::sync::Lazy;
use regex::Regex;

static HEADER_DIVIDER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^_{10,}\s*$").unwrap());
static INLINE_DIVIDER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"=+[^=\n]{0,40}=+").unwrap());

/// Decode raw bytes as UTF-8, falling back to Big5, and normalize line endings to `\n`.
pub fn decode_and_normalize(bytes: &[u8]) -> String {
    let text = if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_string()
    } else {
        let (cow, _enc, had_errors) = encoding_rs::BIG5.decode(bytes);
        if had_errors {
            String::from_utf8_lossy(bytes).to_string()
        } else {
            cow.into_owned()
        }
    };
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Parse the `key: value` header block, preserving every field and its order.
/// Stops at the underscore divider line (10+ underscores).
pub fn parse_header(text: &str) -> (Header, usize) {
    let mut fields = Vec::new();
    let mut consumed_lines = 0;
    for (i, line) in text.lines().enumerate() {
        consumed_lines = i + 1;
        if HEADER_DIVIDER_RE.is_match(line.trim_end()) {
            break;
        }
        if let Some(idx) = line.find([':', '：']) {
            // Fullwidth `：` is 3 bytes in UTF-8; advance by the matched char's length to stay on a boundary.
            let sep_len = line[idx..].chars().next().map_or(1, char::len_utf8);
            let key = line[..idx].trim().to_string();
            let value = line[idx + sep_len..].trim().to_string();
            if !key.is_empty() {
                fields.push((key, value));
            }
        }
    }
    (Header { fields }, consumed_lines)
}

#[derive(Debug, Clone, PartialEq)]
pub enum BodyParse {
    /// No `[<` production-block marker anywhere in the file at all.
    NoProductionBlock,
    /// `[<` found but no matching `>]` after it.
    MissingClose,
    /// Production block present; title (if any) and body extracted.
    Extracted {
        title: Option<String>,
        body: String,
        /// Whether the `[< ... >]` block itself held anything beyond the opening
        /// marker line -- distinguishes a genuinely empty rundown placeholder
        /// (`[< >]`, no cards at all) from a script whose cards exist but never resolved
        /// to a title (e.g. no T2 line anywhere). Both can have `title: None`, but
        /// only the former is safe to skip silently.
        has_content: bool,
        /// Whether a title tag (primary or fallback) was found at all. With a tag but
        /// no filled-in T2 the script is real and only its title is missing.
        title_tag_found: bool,
        /// The tag line, when the title came from the fallback pattern rather than
        /// the normal `[BAR_..大]` -- so the caller can ask a human to check it.
        fallback_tag: Option<String>,
    },
}

/// Strip `===xxx===` divider markers (standalone or inline) and drop any resulting blank lines.
fn strip_inline_dividers(body: &str) -> String {
    let cleaned = INLINE_DIVIDER_RE.replace_all(body, "");
    cleaned
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Index of the first line matching `tag_re`, if any.
fn find_tag_line(block_lines: &[&str], tag_re: &Regex) -> Option<usize> {
    block_lines.iter().position(|l| tag_re.is_match(l.trim()))
}

/// Scan forward from just after a title-tag line for the first `T2`/`t2` line, within
/// the window bounded by the next `[...]` tag line (exclusive) or the end of the
/// block. Blank lines and other noise (a source credit line, a `T1` line, etc.) are
/// skipped rather than treated as "no title" -- real scripts carry both. The window
/// stops at the next tag line so this can never wander into an unrelated card.
fn scan_window_for_t2(block_lines: &[&str], tag_idx: usize) -> Option<String> {
    for line in &block_lines[tag_idx + 1..] {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('[') {
            break;
        }
        // Match the prefix by character, not by byte: a noise line starting with a
        // Chinese character is 3+ bytes long, so a byte-index slice would cut inside it
        // and panic. A bare `T2` with nothing after it is an unfilled card, not a title
        // -- keep scanning rather than giving up, the real one may be further down.
        if let Some(rest) = t.strip_prefix("T2").or_else(|| t.strip_prefix("t2")) {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Parse the production block (`[<` ... `>]`) after the header divider: extract the
/// title and the body (everything after `>]`, trimmed, with inline `===xxx===`
/// divider lines removed).
///
/// Title lookup is two-pass. First `title_tag_pattern` (normally `[BAR_..大]`) is
/// searched for across the whole block; if found, its window is scanned for T2 and
/// that result stands even if no title turns up. Only when `title_tag_pattern`
/// matches nowhere at all does `title_tag_fallback_pattern` (`[BAR]`) get a turn --
/// some scripts (weather rundowns) carry only plain `[BAR]` cards and never a big BAR.
pub fn parse_body(
    text_after_header: &str,
    title_tag_pattern: &str,
    title_tag_fallback_pattern: &str,
) -> BodyParse {
    let title_tag_re = Regex::new(&format!("(?i){}", title_tag_pattern)).unwrap();
    let fallback_re = Regex::new(&format!("(?i){}", title_tag_fallback_pattern)).unwrap();

    let open_idx = match text_after_header.find("[<") {
        Some(i) => i,
        None => return BodyParse::NoProductionBlock,
    };
    let close_idx = match text_after_header[open_idx..].find(">]") {
        Some(i) => open_idx + i,
        None => return BodyParse::MissingClose,
    };

    let block = &text_after_header[open_idx..close_idx];
    let after = &text_after_header[close_idx + 2..];

    let block_lines: Vec<&str> = block.lines().collect();
    let primary_idx = find_tag_line(&block_lines, &title_tag_re);
    let tag_idx = primary_idx.or_else(|| find_tag_line(&block_lines, &fallback_re));
    let title = tag_idx.and_then(|idx| scan_window_for_t2(&block_lines, idx));
    let fallback_tag = match (primary_idx, tag_idx) {
        (None, Some(idx)) => Some(block_lines[idx].trim().to_string()),
        _ => None,
    };
    // block_lines[0] is always the "[<" marker line itself; anything real starts
    // after it.
    let has_content = block_lines[1..].iter().any(|l| !l.trim().is_empty());

    let body_raw = after.trim();
    let body = strip_inline_dividers(body_raw).trim().to_string();

    BodyParse::Extracted { title, body, has_content, title_tag_found: tag_idx.is_some(), fallback_tag }
}

#[cfg(test)]
#[path = "../tests/unit/parse.rs"]
mod tests;
