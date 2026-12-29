pub mod clean;
pub mod config;
pub mod doc_match;
pub mod format;
pub mod gemini;
pub mod guard;
pub mod inews;
pub mod model;
pub mod parse;
pub mod punctuation;
pub mod rundown;
pub mod search;
pub(crate) mod text_fold;

use config::Config;
use model::{Header, NewsEntry, Outcome, StyleClass};

/// 待補稿上的記號：沒有稿頭內文也要寫入的氣象稿（見 `pass_weather_without_body`）。
pub const NO_BODY_PASS_NOTE: &str = "，沒有稿頭內文也寫入";

fn needs_manual(mut entry: NewsEntry, force: bool, cfg: &Config) -> Outcome {
    let class = clean::classify_style(&entry.style, &cfg.filter);
    // 有標題但沒稿頭內文的氣象稿也自動寫入（先留待補稿加記號，等 App 補氣象署概況後由
    // pass_weather_without_body 移入通過）；沒標題或已有內文的不加記號，留人工審查。
    // BS 照樣濾除、force 優先。
    let eligible_no_body_pass = !entry.title.trim().is_empty() && entry.body.trim().is_empty();
    if eligible_no_body_pass {
        if let Some(term) = clean::no_body_pass_term(&entry.slug, &cfg.filter) {
            match class {
                StyleClass::Blocked if !force => return Outcome::FilteredByStyle(entry),
                StyleClass::Unknown if !force => {}
                _ => entry.warnings.push(format!("slug 含「{term}」{NO_BODY_PASS_NOTE}")),
            }
            return Outcome::NeedsManualContent(entry);
        }
    }
    match class {
        StyleClass::Blocked if !force => Outcome::FilteredByStyle(entry),
        _ => Outcome::NeedsManualContent(entry),
    }
}

/// 待補稿裡標記為 `NO_BODY_PASS_NOTE` 且有標題的氣象稿移到通過；須在 App 補完氣象署內文後呼叫。
pub fn pass_weather_without_body(summary: &mut ImportSummary) {
    let manual = std::mem::take(&mut summary.needs_manual);
    for o in manual {
        match o {
            Outcome::NeedsManualContent(mut e)
                if !e.title.trim().is_empty()
                    && e.warnings.iter().any(|w| w.ends_with(NO_BODY_PASS_NOTE)) =>
            {
                let filled = !e.body.trim().is_empty();
                e.warnings.retain(|w| !w.contains("需人工補") && !(filled && w.ends_with(NO_BODY_PASS_NOTE)));
                summary.passed.push(e);
            }
            other => summary.needs_manual.push(other),
        }
    }
}

fn header_value(header: &Header, key: &str) -> String {
    header.get(key).unwrap_or("").trim().to_string()
}

/// Run one decoded txt file through the full Phase-1 pipeline: header parse ->
/// slug-suffix exclusion -> production-block/body/title parse -> style
/// classification -> punctuation normalization.
pub fn process_text(file_name: &str, text: &str, cfg: &Config) -> Outcome {
    let outcome = classify_text(file_name, text, cfg);
    // A blocked 編輯備註 term (`預告`) overrides whichever bucket the style chose.
    let blocked = |e: &NewsEntry| {
        clean::blocked_note_term(&header_value(&e.header, "編輯備註"), &cfg.filter).map(str::to_string)
    };
    match outcome {
        Outcome::Passed(mut e) | Outcome::UnknownStyle(mut e) | Outcome::NeedsManualContent(mut e)
            if blocked(&e).is_some() =>
        {
            let term = blocked(&e).unwrap();
            e.warnings.push(format!("編輯備註含「{}」，已濾除", term));
            Outcome::FilteredByStyle(e)
        }
        other => other,
    }
}

/// Turn any outcome into 解析失敗 keeping its parsed entry so nothing is silently dropped.
fn demote(outcome: Outcome, reason: String) -> Outcome {
    match outcome {
        Outcome::Passed(mut e)
        | Outcome::UnknownStyle(mut e)
        | Outcome::NeedsManualContent(mut e)
        | Outcome::FilteredByStyle(mut e) => {
            e.warnings.insert(0, reason.clone());
            Outcome::ParseFailed { file_name: e.file_name.clone(), reason, entry: Box::new(e) }
        }
        Outcome::ParseFailed { file_name, reason: inner, mut entry } => {
            let reason = format!("{reason}；{inner}");
            entry.warnings[0] = reason.clone();
            Outcome::ParseFailed { file_name, reason, entry }
        }
    }
}

fn build_entry(file_name: &str, header: Header, style: &str, cfg: &Config) -> NewsEntry {
    let editor_note = header_value(&header, "編輯備註");
    NewsEntry {
        file_name: file_name.to_string(),
        slug: header_value(&header, "新聞名稱(標題)"),
        style: style.to_string(),
        time: header_value(&header, "累積時間"),
        group: header_value(&header, "組"),
        slug_marker: clean::slug_marker(&editor_note, &cfg.annotations),
        tel_marker: clean::tel_marker(style, &editor_note, &cfg.filter).to_string(),
        header,
        ..NewsEntry::default()
    }
}

fn prefixed_title(slug: &str, editor_note: &str, style: &str, title_norm: &str, cfg: &Config) -> String {
    format!("{}{}", clean::title_prefix(slug, editor_note, style, title_norm, &cfg.annotations), title_norm)
}

fn parse_failed(file_name: &str, header: Header, rest: &str, reason: String, cfg: &Config) -> Outcome {
    let style = header_value(&header, "樣式");
    let mut entry = build_entry(file_name, header, &style, cfg);
    entry.body = rest.trim().to_string();
    entry.warnings.push(reason.clone());
    Outcome::ParseFailed { file_name: file_name.to_string(), reason, entry: Box::new(entry) }
}

/// The entry for a file that blew up mid-parse: only its name is trustworthy.
fn bare_failure(file_name: &str, reason: String) -> Outcome {
    let entry = NewsEntry {
        file_name: file_name.to_string(),
        slug: file_name.trim_end_matches(".txt").to_string(),
        warnings: vec![reason.clone()],
        ..NewsEntry::default()
    };
    Outcome::ParseFailed { file_name: file_name.to_string(), reason, entry: Box::new(entry) }
}

struct StyleDecision {
    style: String,
    inferred_style: Option<String>,
    note_style_hint: Option<String>,
    pass_reason: Option<String>,
}

fn classify_text(file_name: &str, text: &str, cfg: &Config) -> Outcome {
    let text = parse::decode_and_normalize(text.as_bytes());
    let (header, header_lines) = parse::parse_header(&text);

    let slug = header_value(&header, "新聞名稱(標題)");
    let mut style = header_value(&header, "樣式");
    let editor_note = header_value(&header, "編輯備註");

    // Rows marked "not news" are still parsed and demoted to 解析失敗 so nothing drops silently.
    let mut skip_reason = None;
    if clean::is_excluded_slug(&slug, &cfg.filter) {
        skip_reason = Some("slug 結尾是排除字尾（如 SOU），判定為非新聞稿".to_string());
    }

    // 「專」開頭強制通過（SOU 字尾與編輯備註「預告」仍優先）。
    let mut pass_reason = clean::force_pass_prefix(&slug, &cfg.filter)
        .map(|p| format!("slug 以「{p}」開頭，不論樣式一律通過"));

    // `D` 可能是 DLIVE 也可能是 DRY：看 slug／編輯備註有沒有連線類的詞。
    let mut inferred_style = None;
    if let Some((resolved, hit)) = clean::resolve_ambiguous_style(&style, &slug, &editor_note, &cfg.filter) {
        inferred_style = Some(match hit {
            Some(t) => format!("樣式「{style}」，slug／編輯備註含「{t}」，判定為「{resolved}」"),
            None => format!("樣式「{style}」，slug／編輯備註沒有連線類的詞，判定為「{resolved}」"),
        });
        style = resolved;
    }

    // Recover style from slug or 影像編號 before the blank-樣式 structure check.
    if style.is_empty() {
        if let Some(from_slug) = clean::style_from_slug(&slug, &cfg.filter) {
            inferred_style = Some(format!("樣式空白，依 slug 判定為「{from_slug}」"));
            style = from_slug;
        } else {
            let video_id = header_value(&header, "影像編號");
            if let Some(from_id) = clean::style_from_video_id(&video_id, &cfg.filter) {
                inferred_style = Some(format!("樣式空白，依影像編號 {video_id} 判定為「{from_id}」"));
                style = from_id;
            }
        }
    }

    let rest: String = text.lines().skip(header_lines).collect::<Vec<_>>().join("\n");
    let body_parse = parse::parse_body(
        &rest,
        &cfg.filter.title_tag_pattern,
        &cfg.filter.title_tag_fallback_pattern,
    );

    // Blank 樣式 is treated as rundown structure unless slug has a timecode, body-pass term,
    // or 編輯備註 names a format (remark prose only keeps it in 未知樣式, never sets style).
    let mut note_style_hint = None;
    if style.is_empty() && pass_reason.is_none() {
        let timecode = cfg.filter.blank_style_timecode_pass.then(|| clean::slug_timecode(&slug)).flatten();
        let has_body = matches!(&body_parse, parse::BodyParse::Extracted { body, .. } if !clean::strip_body_markers(body, &cfg.clean).trim().is_empty());
        let body_term = clean::body_pass_term(&slug, &cfg.filter).filter(|_| {
            has_body || clean::no_body_pass_term(&slug, &cfg.filter).is_some()
        });
        if timecode.is_some() {
            pass_reason = Some("樣式空白，依 slug 時間標判定為新聞".to_string());
        } else if let Some(t) = body_term {
            pass_reason = Some(format!("樣式空白，slug 含「{t}」且有內文，判定為新聞"));
        } else {
            match clean::note_style_term(&editor_note, &cfg.filter) {
                Some(t) => note_style_hint = Some(format!("樣式空白，編輯備註含「{t}」，未自動判定樣式，請人工確認")),
                None if skip_reason.is_none() => {
                    skip_reason = Some("樣式空白，slug 與編輯備註也判斷不出樣式，判定為節目結構".to_string())
                }
                None => {}
            }
        }
    }

    let decision = StyleDecision { style, inferred_style, note_style_hint, pass_reason };
    let outcome = classify_body(file_name, &rest, header, body_parse, decision, cfg);
    match skip_reason {
        Some(reason) => demote(outcome, reason),
        None => outcome,
    }
}

fn classify_body(
    file_name: &str,
    rest: &str,
    header: Header,
    body_parse: parse::BodyParse,
    decision: StyleDecision,
    cfg: &Config,
) -> Outcome {
    let force = decision.pass_reason.is_some();
    let style = decision.style;
    // 註記 is deliberately not read: in practice it holds a camera operator's name.
    let editor_note = header_value(&header, "編輯備註");

    let (title_raw, body_raw, has_content, title_tag_found, fallback_tag) = match body_parse {
        parse::BodyParse::NoProductionBlock => {
            if style.eq_ignore_ascii_case("TEL") {
                let mut entry = build_entry(file_name, header, &style, cfg);
                entry.slug = format!("TEL{}", entry.slug);
                // slug already starts with TEL (legacy rule), don't stack (TEL).
                entry.tel_marker.clear();
                entry.warnings.push("TEL 無稿頭內容，需人工補稿".to_string());
                return needs_manual(entry, force, cfg);
            }
            return parse_failed(file_name, header, rest, "找不到製作區（[< ... >]）".to_string(), cfg);
        }
        parse::BodyParse::MissingClose => {
            return parse_failed(file_name, header, rest, "製作區缺少結尾 >]".to_string(), cfg);
        }
        parse::BodyParse::Extracted { title, body, has_content, title_tag_found, fallback_tag } => {
            (title, body, has_content, title_tag_found, fallback_tag)
        }
    };

    let body_cleaned = clean::strip_body_markers(&body_raw, &cfg.clean);

    let push_style_notes = |warnings: &mut Vec<String>| {
        if let Some(ref s) = decision.inferred_style {
            warnings.push(s.clone());
        }
        if let Some(ref h) = decision.note_style_hint {
            warnings.push(h.clone());
        }
        if let Some(ref p) = decision.pass_reason {
            warnings.push(p.clone());
        }
        // Plain [BAR] is normal for weather rundowns; only warn for non-[BAR] fallback segment cards.
        if let Some(tag) = fallback_tag.as_deref().filter(|t| !t.eq_ignore_ascii_case("[BAR]")) {
            warnings.push(format!("找不到 [BAR_..大] 標題標記，標題取自第一張 {tag} 字卡，請確認"));
        }
    };

    match (title_raw, body_cleaned.is_empty()) {
        (None, true) if !has_content => parse_failed(
            file_name,
            header,
            "",
            "製作區是空的、也沒有稿頭內文，判定為節目結構".to_string(),
            cfg,
        ),
        (None, true) => {
            let mut entry = build_entry(file_name, header, &style, cfg);
            entry.warnings.push("找不到標題且無稿頭內文，需人工補稿".to_string());
            push_style_notes(&mut entry.warnings);
            needs_manual(entry, force, cfg)
        }
        (None, false) if title_tag_found => {
            let r = punctuation::normalize(&body_cleaned, &cfg.punctuation);
            let mut entry = build_entry(file_name, header, &style, cfg);
            entry.body = clean::join_lines(&r.text);
            entry.raw_body = body_raw;
            entry.warnings = r.warnings;
            entry.warnings.push("有標題標記但 T2 空白，需人工補標題".to_string());
            push_style_notes(&mut entry.warnings);
            needs_manual(entry, force, cfg)
        }
        (None, false) => parse_failed(file_name, header, &body_cleaned, "找不到標題標記".to_string(), cfg),
        (Some(title), true) => {
            let r = punctuation::normalize_title(&title, &cfg.punctuation);
            let mut entry = build_entry(file_name, header, &style, cfg);
            entry.title = prefixed_title(&entry.slug, &editor_note, &style, &r.text, cfg);
            entry.raw_title = title;
            entry.warnings = r.warnings;
            entry.warnings.push("找到標題但無稿頭內文，需人工補稿".to_string());
            push_style_notes(&mut entry.warnings);
            needs_manual(entry, force, cfg)
        }
        (Some(title), false) => {
            let title_res = punctuation::normalize_title(&title, &cfg.punctuation);
            // Marker stripping above must precede punctuation normalization (`.` -> `、`).
            let body_res = punctuation::normalize(&body_cleaned, &cfg.punctuation);
            let mut warnings = title_res.warnings;
            warnings.extend(body_res.warnings);
            if clean::is_flagged_style(&style, &cfg.filter) {
                warnings.push(format!("樣式「{}」可回寫但請確認", style));
            } else if clean::is_tel_by_note(&style, &editor_note) {
                warnings.push(format!("樣式「{}」、編輯備註有「掐」，判定為電連，可回寫但請確認", style));
            }
            push_style_notes(&mut warnings);

            let mut entry = build_entry(file_name, header, &style, cfg);
            entry.title = prefixed_title(&entry.slug, &editor_note, &style, &title_res.text, cfg);
            entry.body = clean::join_lines(&body_res.text);
            entry.raw_title = title;
            entry.raw_body = body_raw;
            entry.warnings = warnings;

            if force {
                return Outcome::Passed(entry);
            }
            match clean::classify_style(&style, &cfg.filter) {
                StyleClass::Allowed => Outcome::Passed(entry),
                StyleClass::Blocked => Outcome::FilteredByStyle(entry),
                StyleClass::Unknown => Outcome::UnknownStyle(entry),
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportSummary {
    pub loaded: usize,
    pub passed: Vec<NewsEntry>,
    pub filtered: Vec<Outcome>,
    pub unknown: Vec<Outcome>,
    pub needs_manual: Vec<Outcome>,
    pub failed: Vec<Outcome>,
}

/// Panic boundary around `process_text` so one malformed script cannot crash the batch.
fn isolate<F: FnOnce() -> Outcome>(file_name: &str, f: F) -> Outcome {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(outcome) => outcome,
        Err(payload) => {
            let detail = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "未知錯誤".to_string());
            bare_failure(file_name, format!("解析時發生未預期錯誤：{detail}"))
        }
    }
}

pub fn import_files(files: &[(String, String)], cfg: &Config) -> ImportSummary {
    let mut summary = ImportSummary::default();
    for (name, text) in files {
        let outcome = isolate(name, || process_text(name, text, cfg));
        match outcome {
            Outcome::Passed(e) => {
                summary.loaded += 1;
                summary.passed.push(e);
            }
            o @ Outcome::FilteredByStyle { .. } => {
                summary.loaded += 1;
                summary.filtered.push(o);
            }
            o @ Outcome::UnknownStyle(_) => {
                summary.loaded += 1;
                summary.unknown.push(o);
            }
            o @ Outcome::NeedsManualContent(_) => {
                summary.loaded += 1;
                summary.needs_manual.push(o);
            }
            o @ Outcome::ParseFailed { .. } => {
                summary.loaded += 1;
                summary.failed.push(o);
            }
        }
    }
    summary
}

#[cfg(test)]
#[path = "../tests/unit/lib.rs"]
mod tests;
