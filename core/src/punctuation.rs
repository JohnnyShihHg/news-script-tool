use crate::config::PunctuationConfig;
use regex::Regex;
use once_cell::sync::Lazy;

// URL character class is restricted to ASCII URL-safe characters so the match
// naturally stops at the first CJK character even when there's no whitespace
// separating a URL from the following prose (real scripts do this).
/// Byte-indexed mask of which positions in `input` sit inside a URL, so other passes
/// (marker stripping in `clean`) can leave URLs alone the same way this module does.
pub(crate) fn url_mask(input: &str) -> Vec<bool> {
    let mut mask = vec![false; input.len()];
    for m in URL_RE.find_iter(input) {
        mask[m.start()..m.end()].fill(true);
    }
    mask
}

static URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)(?:https?|ftp)[:：]//[A-Za-z0-9\-._~:/?#\[\]@!$&'()*+,;=%]+|www\.[A-Za-z0-9\-._~:/?#\[\]@!$&'()*+,;=%]+",
    )
    .unwrap()
});

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PunctuationResult {
    pub text: String,
    pub warnings: Vec<String>,
}

/// Normalize punctuation per spec §4: paired straight quotes -> corner brackets,
/// `.` -> `、` unless flanked by digits on both sides, and a handful of halfwidth
/// symbols -> fullwidth. URLs are protected from every transform, and whitespace
/// (other than leading/trailing trim) is preserved.
pub fn normalize(input: &str, cfg: &PunctuationConfig) -> PunctuationResult {
    let input = input.trim();
    let is_url = if cfg.protect_urls { url_mask(input) } else { vec![false; input.len()] };

    let mut warnings = Vec::new();
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut out = String::with_capacity(input.len());
    let mut quote_open = false;
    let mut quote_count = 0usize;

    for (idx, (byte_i, c)) in chars.iter().enumerate() {
        if is_url[*byte_i] {
            out.push(*c);
            continue;
        }

        if cfg.quotes_to_corner && *c == '"' {
            quote_count += 1;
            out.push(if quote_open { '」' } else { '「' });
            quote_open = !quote_open;
            continue;
        }

        if cfg.dot_to_enumeration && *c == '.' {
            let prev_digit = idx > 0 && {
                let (pb, pc) = chars[idx - 1];
                !is_url[pb] && pc.is_ascii_digit()
            };
            let next_digit = idx + 1 < chars.len() && {
                let (nb, nc) = chars[idx + 1];
                !is_url[nb] && nc.is_ascii_digit()
            };
            if prev_digit && next_digit {
                out.push('.');
            } else {
                out.push('、');
            }
            continue;
        }

        let mapped = cfg.map.get(&c.to_string());
        if let Some(m) = mapped {
            out.push_str(m);
            continue;
        }

        out.push(*c);
    }

    if !quote_count.is_multiple_of(2) {
        warnings.push(format!("引號數量為單數（{} 個），請確認「」配對是否正確", quote_count));
    }

    PunctuationResult { text: out, warnings }
}

/// 標題用的 `normalize`：`.` 轉頓號看 `title_dot_to_enumeration`，其他規則一樣。
pub fn normalize_title(input: &str, cfg: &PunctuationConfig) -> PunctuationResult {
    let cfg = PunctuationConfig { dot_to_enumeration: cfg.title_dot_to_enumeration, ..cfg.clone() };
    normalize(input, &cfg)
}

#[cfg(test)]
#[path = "../tests/unit/punctuation.rs"]
mod tests;
