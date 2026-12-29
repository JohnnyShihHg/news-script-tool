use crate::config::{AnnotationsConfig, CleanConfig, FilterConfig};
use crate::model::StyleClass;
use crate::text_fold::fold_lower;

/// Symbols producers leave at the start of a line as iNews control runs (`.^_^`).
/// `-` is deliberately excluded: a leading dash can be legitimate prose.
const LEADING_MARKERS: &[char] = &['.', '^', '_', '~', '*', '=', '+', '|', '\\', '/', '#'];

/// Trailing junk to shave off the end of the body. CJK punctuation is absent on
/// purpose so a closing `。` survives.
const TRAILING_MARKERS: &[char] =
    &['.', '^', '_', '~', '*', '=', '+', '|', '\\', '/', '#', '-', ' ', '\t'];

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        let n = c as u32;
        (0x4E00..=0x9FFF).contains(&n) || (0x3400..=0x4DBF).contains(&n)
    })
}

/// Strip leading/line-only producer markers and trailing junk.
/// Must run BEFORE `punctuation::normalize` (which rewrites `.` to `、`); never edits mid-sentence punctuation.
pub fn strip_body_markers(body: &str, cfg: &CleanConfig) -> String {
    let mut out_lines: Vec<String> = Vec::new();

    for line in body.lines() {
        let was_blank = line.trim().is_empty();
        let has_url = !crate::punctuation::url_mask(line).iter().all(|b| !b);

        let mut current = line.to_string();
        if cfg.strip_marker_symbols {
            current = strip_line_markers(&current);
        }

        // Blank lines are paragraph structure and survive as-is. A line that became
        // blank only because it was nothing but markers (`##`) is dropped instead --
        // keeping it would leave a stray gap where the note used to be.
        if was_blank {
            out_lines.push(current);
            continue;
        }
        if current.trim().is_empty() {
            continue;
        }

        // A line carrying a URL is content even with no Chinese in it, so the
        // non-CJK rule must not swallow it.
        if cfg.drop_non_cjk_lines && !has_cjk(&current) && !has_url {
            continue;
        }

        out_lines.push(current);
    }

    let mut text = out_lines.join("\n");

    if cfg.strip_trailing_symbols {
        text = text.trim_end_matches(|c: char| TRAILING_MARKERS.contains(&c) || c == '\n').to_string();
    }

    text.trim().to_string()
}

/// Collapse a body onto a single line. Reporters break lines mid-sentence at will and
/// the destination wraps on its own, so line breaks carry no meaning in the output.
/// Chinese joins directly; a space is kept only between two ASCII word characters so
/// `APP\n下載` stays tight but `iPhone\n17` doesn't fuse into `iPhone17`.
pub fn join_lines(body: &str) -> String {
    let mut out = String::new();
    for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let needs_space = matches!(
            (out.chars().last(), line.chars().next()),
            (Some(a), Some(b)) if a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric()
        );
        if needs_space {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

fn strip_line_markers(line: &str) -> String {
    let url = crate::punctuation::url_mask(line);

    // Leading control run: only strip while outside a URL, so a line that *starts*
    // with a URL is left completely alone.
    let mut start = 0usize;
    for (i, c) in line.char_indices() {
        if url.get(i).copied().unwrap_or(false) {
            break;
        }
        if LEADING_MARKERS.contains(&c) || c == ' ' || c == '\t' {
            start = i + c.len_utf8();
        } else {
            break;
        }
    }

    // Only the leading run is removed; mid-sentence punctuation is never altered.
    line[start..].to_string()
}

/// Marker for the slug line from 編輯備註. Never modifies `slug` (used for doc matching); most restrictive wins.
pub fn slug_marker(editor_note: &str, cfg: &AnnotationsConfig) -> String {
    let note = fold_lower(editor_note);
    if note.is_empty() {
        return String::new();
    }
    if find_folded_term(&note, &cfg.no_upload_terms).is_some() {
        cfg.no_upload_label.clone()
    } else if find_folded_term(&note, &cfg.copyright_terms).is_some() {
        cfg.copyright_label.clone()
    } else if find_folded_term(&note, &cfg.allowed_upload_terms).is_some() {
        cfg.allowed_upload_label.clone()
    } else {
        String::new()
    }
}

/// 依 `slug_title_prefixes`（`詞=前綴`）找出 slug 命中的第一個標題前綴。
fn slug_title_prefix(slug: &str, cfg: &AnnotationsConfig) -> Option<String> {
    let hay = fold_lower(slug);
    if hay.is_empty() {
        return None;
    }
    cfg.slug_title_prefixes.iter().find_map(|entry| {
        let (term, prefix) = split_alias(entry)?;
        (!term.is_empty() && !prefix.is_empty() && hay.contains(&fold_lower(&term))).then_some(prefix)
    })
}

/// Prefix for the on-screen title: slug-matched prefix first (e.g. `淑麗` -> `【淑麗氣象】`),
/// then 獨家 when the note marks an exclusive, otherwise 最新 when the style is a breaking-news
/// format. Only one prefix should appear.
///
/// Returns an empty string when the title already carries any configured prefix, so a headline a
/// producer prefixed by hand never ends up as 「最新》最新》…」 or stacked prefixes.
pub fn title_prefix(slug: &str, editor_note: &str, style: &str, title: &str, cfg: &AnnotationsConfig) -> String {
    let slug_chosen = slug_title_prefix(slug, cfg);
    let note = editor_note.trim();
    let is_exclusive = cfg
        .exclusive_terms
        .iter()
        .any(|t| !t.is_empty() && note.contains(t.as_str()));

    let chosen = if let Some(prefix) = slug_chosen {
        prefix
    } else if is_exclusive {
        cfg.exclusive_prefix.clone()
    } else if cfg.latest_styles.iter().any(|s| style_eq(s, style)) {
        cfg.latest_prefix.clone()
    } else {
        return String::new();
    };

    let trimmed = title.trim_start();
    let has_slug_prefix = cfg.slug_title_prefixes.iter().any(|entry| {
        split_alias(entry)
            .is_some_and(|(term, prefix)| !term.is_empty() && !prefix.is_empty() && trimmed.starts_with(prefix.as_str()))
    });
    if chosen.is_empty()
        || trimmed.starts_with(chosen.as_str())
        || (!cfg.exclusive_prefix.is_empty() && trimmed.starts_with(cfg.exclusive_prefix.as_str()))
        || (!cfg.latest_prefix.is_empty() && trimmed.starts_with(cfg.latest_prefix.as_str()))
        || has_slug_prefix
    {
        return String::new();
    }
    chosen
}

fn eq_ci(a: &str, b: &str) -> bool {
    fold_lower(a) == fold_lower(b)
}

/// 樣式比對用的鍵：`fold_lower` 之後再去掉連字號和空白，`D-LIVE`、`D LIVE`、`DLIVE` 視為同一種。
pub fn style_key(s: &str) -> String {
    fold_lower(s).chars().filter(|c| *c != '-' && !c.is_whitespace()).collect()
}

fn find_folded_term<'a>(folded_hay: &str, terms: &'a [String]) -> Option<&'a str> {
    terms
        .iter()
        .map(|t| t.trim())
        .find(|t| !t.is_empty() && folded_hay.contains(&fold_lower(t)))
}

fn split_alias(entry: &str) -> Option<(String, String)> {
    let normalized = entry.replace('＝', "=");
    let (left, right) = normalized.split_once('=')?;
    Some((left.trim().to_string(), right.trim().to_string()))
}

fn style_eq(a: &str, b: &str) -> bool {
    style_key(a) == style_key(b)
}

pub fn classify_style(style: &str, cfg: &FilterConfig) -> StyleClass {
    if cfg.allowed_styles.iter().any(|s| style_eq(s, style)) {
        StyleClass::Allowed
    } else if cfg.blocked_styles.iter().any(|s| style_eq(s, style)) {
        StyleClass::Blocked
    } else {
        StyleClass::Unknown
    }
}

pub fn is_flagged_style(style: &str, cfg: &FilterConfig) -> bool {
    cfg.flag_styles.iter().any(|s| style_eq(s, style))
}

/// 電連類稿件在 slug 行最前面加的標記（使用者 12/08 的新規劃）。
pub const TEL_MARKER: &str = "(TEL)";

/// 樣式寫 SL／SLIVE、編輯備註寫「掐」（掐1305、掐14:36、掐09…）的稿其實是電連：帳面樣式
/// 不改，只是判定成電連。本地紀錄 11/25～12/08 裡這種稿整天都有（07、11、14～17 點），
/// 不限 1400／1500。
pub fn is_tel_by_note(style: &str, editor_note: &str) -> bool {
    (style_eq(style, "SL") || style_eq(style, "SLIVE")) && editor_note.contains('掐')
}

/// 電連類（樣式在 `flag_styles`：TEL／電連／電聯，或 SL／SLIVE＋備註「掐」）回 `(TEL)`，其他回空字串。
pub fn tel_marker(style: &str, editor_note: &str, cfg: &FilterConfig) -> &'static str {
    if is_flagged_style(style, cfg) || is_tel_by_note(style, editor_note) {
        TEL_MARKER
    } else {
        ""
    }
}

/// 一個樣式可能代表兩種東西（`D` = DLIVE 或 DRY）時，依 slug／編輯備註決定實際樣式。
/// 回傳 (實際樣式, 判斷依據的詞)；樣式不在 `ambiguous_styles` 裡就是 None。
pub fn resolve_ambiguous_style(
    style: &str,
    slug: &str,
    editor_note: &str,
    cfg: &FilterConfig,
) -> Option<(String, Option<String>)> {
    let (_, rule) = cfg.ambiguous_styles.iter().find(|(k, _)| style_eq(k, style))?;
    let hay = format!("{} {}", fold_lower(slug), fold_lower(editor_note));
    let hit = find_folded_term(&hay, &rule.live_terms).map(str::to_string);
    let chosen = if hit.is_some() { &rule.live_style } else { &rule.else_style };
    Some((chosen.trim().to_string(), hit))
}

/// Style inferred from slug when 樣式 is blank; returns the configured term so it matches `allowed_styles`.
pub fn style_from_slug(slug: &str, cfg: &FilterConfig) -> Option<String> {
    style_term_in(slug, cfg)
}

/// Format hint from 編輯備註 when 樣式 is blank (keeps row in 未知樣式; never auto-assigns style from prose).
pub fn note_style_term(editor_note: &str, cfg: &FilterConfig) -> Option<String> {
    style_term_in(editor_note, cfg)
}

/// Style from the 影像編號 suffix (`20261023-585-X5` → `SL` under `X5=SL`).
pub fn style_from_video_id(video_id: &str, cfg: &FilterConfig) -> Option<String> {
    let last = video_id.trim().rsplit('-').next().unwrap_or("");
    if last.is_empty() {
        return None;
    }
    cfg.video_id_styles.iter().find_map(|pair| {
        let (suffix, style) = split_alias(pair)?;
        (eq_ci(&suffix, last) && !style.is_empty()).then_some(style)
    })
}

/// slug 去掉開頭的括號標記（`(寰)`、`（寰）`、`[xx]`、`【xx】`，可以連續好幾個）。
fn strip_leading_tags(slug: &str) -> &str {
    let mut s = slug.trim_start();
    loop {
        let close = match s.chars().next() {
            Some('(') => ')',
            Some('（') => '）',
            Some('[') => ']',
            Some('【') => '】',
            _ => return s,
        };
        match s.find(close) {
            Some(i) => s = s[i + close.len_utf8()..].trim_start(),
            None => return s,
        }
    }
}

/// slug（去掉開頭的括號標記後）以 `force_pass_slug_prefixes` 其中一個開頭：不管樣式一律通過。
pub fn force_pass_prefix(slug: &str, cfg: &FilterConfig) -> Option<String> {
    let head = fold_lower(strip_leading_tags(slug));
    cfg.force_pass_slug_prefixes
        .iter()
        .find(|p| !p.trim().is_empty() && head.starts_with(&fold_lower(p)))
        .map(|p| p.trim().to_string())
}

/// slug 含 `blank_style_body_pass_terms` 其中一個（`氣象`）：樣式空白時，有內文就通過。
pub fn body_pass_term(slug: &str, cfg: &FilterConfig) -> Option<String> {
    find_folded_term(&fold_lower(slug), &cfg.blank_style_body_pass_terms).map(str::to_string)
}

/// slug 含 `no_body_pass_terms` 其中一個（`氣象`）：沒有稿頭內文也通過。
pub fn no_body_pass_term(slug: &str, cfg: &FilterConfig) -> Option<String> {
    find_folded_term(&fold_lower(slug), &cfg.no_body_pass_terms).map(str::to_string)
}

/// slug 以 4 位數時間標結尾（`0000`～`2459`），回傳該時間標；`=` 開頭或含 `==` 為節目結構。
pub fn slug_timecode(slug: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^(.*?\D)(\d{4})(?:\([^()]*\)|-\d{1,2})*$").unwrap()
    });
    let s = fold_lower(slug);
    if s.starts_with('=') || s.contains("==") {
        return None;
    }
    let caps = RE.captures(&s)?;
    let digits = &caps[2];
    let (hh, mm): (u32, u32) = (digits[..2].parse().ok()?, digits[2..].parse().ok()?);
    (hh <= 24 && mm <= 59 && !caps[1].trim().is_empty()).then(|| digits.to_string())
}

/// 每個詞可以寫成 `詞=樣式`（`推稿標=推播`）：比中「詞」、判成「樣式」。沒有 `=` 就是詞本身。
fn style_term_in(text: &str, cfg: &FilterConfig) -> Option<String> {
    let hay = fold_lower(text);
    cfg.slug_style_terms.iter().find_map(|entry| {
        let (term, style) = match split_alias(entry) {
            Some((t, s)) if !s.is_empty() => (t, s),
            Some((t, _)) => (t.clone(), t),
            None => {
                let t = entry.trim().to_string();
                (t.clone(), t)
            }
        };
        (!term.is_empty() && hay.contains(&fold_lower(&term))).then_some(style)
    })
}

/// 編輯備註 contains one of the terms that filter a story out regardless of style.
pub fn blocked_note_term<'a>(editor_note: &str, cfg: &'a FilterConfig) -> Option<&'a str> {
    find_folded_term(&fold_lower(editor_note), &cfg.blocked_note_terms)
}

/// slug ends with one of the excluded suffixes (e.g. `SOU`), case-insensitive.
pub fn is_excluded_slug(slug: &str, cfg: &FilterConfig) -> bool {
    let slug = fold_lower(slug);
    cfg.excluded_slug_suffixes
        .iter()
        .any(|suf| !fold_lower(suf).is_empty() && slug.ends_with(&fold_lower(suf)))
}

#[cfg(test)]
#[path = "../tests/unit/clean_slug_style.rs"]
mod slug_style_tests;

#[cfg(test)]
#[path = "../tests/unit/clean_marker.rs"]
mod marker_tests;

#[cfg(test)]
#[path = "../tests/unit/clean_annotation.rs"]
mod annotation_tests;
