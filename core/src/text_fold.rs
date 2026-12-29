/// Fold fullwidth ASCII (`0xFF01..=0xFF5E`) and fullwidth space (`U+3000`) to halfwidth.
pub(crate) fn fold_char(c: char) -> char {
    match c as u32 {
        code @ 0xFF01..=0xFF5E => char::from_u32(code - 0xFEE0).unwrap_or(c),
        0x3000 => ' ',
        _ => c,
    }
}

/// Fold fullwidth ASCII/space and collapse whitespace into `out` without extra allocations.
pub(crate) fn fold_whitespace_into(s: &str, out: &mut String) {
    out.clear();
    let mut pending_space = false;
    for raw in s.chars() {
        let c = fold_char(raw);
        if c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
        }
    }
}

/// Fold fullwidth ASCII/space and collapse whitespace (preserving case).
pub(crate) fn fold_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    fold_whitespace_into(s, &mut out);
    out
}

/// Trim, fold fullwidth ASCII/space, trim again, and lowercase.
pub(crate) fn fold_lower(s: &str) -> String {
    s.trim()
        .chars()
        .map(fold_char)
        .collect::<String>()
        .trim()
        .to_lowercase()
}

/// Fold fullwidth ASCII/space, lowercase, and collapse whitespace (for search matching).
pub fn fold_lower_ws(s: &str) -> String {
    let folded: String = s.chars().map(fold_char).flat_map(char::to_lowercase).collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}
