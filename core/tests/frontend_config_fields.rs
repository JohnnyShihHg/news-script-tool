//! 前端用到的設定欄位，後端的預設設定都要有（AUDIT_REPORT #8）。
//!
//! app.js 以前在 19 處寫 `?? 10`、`?? 120` 這種預設值，跟 `config.rs` 各寫一份；現在前端直接用
//! `get_config` 回傳的值（`Config` 整份序列化，每個欄位都有 serde 預設）。這個測試把 app.js 裡
//! 讀設定的地方全部找出來，確認每個欄位在 `Config::default()` 序列化後都存在、不是 null ——
//! 新增設定欄位卻忘了在 Rust 加預設值，或前端打錯欄位名稱，這裡就會失敗。
//!
//! 找的寫法：`config.<區塊>.<欄位>`、`inewsCfg.<欄位>`（= config.inews）、以及設定頁的
//! `"<區塊>.<欄位>"` 路徑字串（`num(…, "inews.sweep_delay_minutes", …)`、`data-cfg="…"`）。

use news_script_core::config::Config;
use regex::Regex;
use std::collections::BTreeSet;

fn collect_js(dir: &std::path::Path, out: &mut String) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("讀不到 {}：{e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_js(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "js") {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("讀不到 {}：{e}", path.display()));
            out.push_str(&text);
            out.push('\n');
        }
    }
}

fn app_js() -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src");
    let mut out = String::new();
    collect_js(&dir, &mut out);
    assert!(!out.is_empty(), "app/src 裡找不到任何 .js 檔");
    out
}

fn used_fields(js: &str, sections: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let dotted = Regex::new(r"\bconfig\??\.([a-z_]+)\??\.([a-z_]+)").unwrap();
    for c in dotted.captures_iter(js) {
        out.insert((c[1].to_string(), c[2].to_string()));
    }
    let inews = Regex::new(r"\binewsCfg\.([a-z_]+)").unwrap();
    for c in inews.captures_iter(js) {
        out.insert(("inews".to_string(), c[1].to_string()));
    }
    let quoted = Regex::new(r#"["'`]([a-z_]+)\.([a-z_]+)["'`]"#).unwrap();
    for c in quoted.captures_iter(js) {
        if sections.contains(&c[1]) {
            out.insert((c[1].to_string(), c[2].to_string()));
        }
    }
    out
}

#[test]
fn every_setting_the_frontend_reads_has_a_backend_default() {
    let defaults = serde_json::to_value(Config::default()).unwrap();
    let sections: BTreeSet<String> = defaults.as_object().unwrap().keys().cloned().collect();
    let used = used_fields(&app_js(), &sections);
    assert!(used.len() > 40, "app.js 裡找到的設定欄位太少（{}），比對的寫法可能變了", used.len());
    // 一定要涵蓋以前寫死預設值的那幾個（數字、字串、清單、勾選）。
    for f in [
        "inews.sweep_delay_minutes",
        "inews.anomaly_threshold_seconds",
        "inews.write_stable_rounds",
        "inews.unknown_review_volume",
        "inews.broadcast_day_start",
        "inews.write_start",
        "inews.prelist_queue",
        "inews.program_divider_format",
        "inews.programs",
        "inews.unknown_review_sound_kind",
        "inews.off_air_on_empty",
        "inews.correct_time",
        "import.default_folder",
        "filter.force_pass_slug_prefixes",
        "filter.no_body_pass_terms",
        "filter.blank_style_timecode_pass",
        "evening.window_start",
        "evening.blocked_styles",
        "evening.anchors",
        "annotations.exclusive_prefix",
        "output.keyword_csv_line",
    ] {
        let (s, k) = f.split_once('.').unwrap();
        assert!(used.contains(&(s.to_string(), k.to_string())), "沒有找到 {f}，比對的寫法可能變了");
    }
    let missing: Vec<String> = used
        .iter()
        .filter(|(s, f)| defaults.get(s).and_then(|v| v.get(f)).is_none_or(|v| v.is_null()))
        .map(|(s, f)| format!("{s}.{f}"))
        .collect();
    assert!(
        missing.is_empty(),
        "app.js 用到、但 Config::default() 沒有（或是 null）的設定：{missing:?}\n\
         請在 core/src/config.rs 加 serde 預設值，不要在前端寫 `?? 數字`。"
    );
}

fn is_regex_prefix(prev: Option<u8>, out: &str) -> bool {
    match prev {
        None => true,
        Some(b) if b"(=:,[!&|?{};~^+-*%<>".contains(&b) => true,
        Some(b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' => {
            ["return", "case", "typeof", "void", "delete", "throw", "yield", "await", "else", "in", "of"]
                .iter()
                .any(|kw| {
                    out.ends_with(kw)
                        && out.as_bytes().get(out.len().wrapping_sub(kw.len() + 1)).is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_' && *c != b'$')
                })
        }
        _ => false,
    }
}

fn push_char(src: &str, i: &mut usize, out: &mut String, prev_sig: &mut Option<u8>) {
    let ch = src[*i..].chars().next().unwrap();
    out.push(ch);
    if !ch.is_ascii_whitespace() {
        *prev_sig = if ch.is_ascii() { Some(ch as u8) } else { Some(b'a') };
    }
    *i += ch.len_utf8();
}

fn strip_js_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut prev_sig: Option<u8> = None;
    let mut template_brace_stack: Vec<usize> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
            continue;
        }
        if b == b'/' && is_regex_prefix(prev_sig, &out) {
            push_char(src, &mut i, &mut out, &mut prev_sig);
            let mut in_class = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    if i < bytes.len() {
                        push_char(src, &mut i, &mut out, &mut prev_sig);
                    }
                    continue;
                }
                if bytes[i] == b'[' {
                    in_class = true;
                } else if bytes[i] == b']' {
                    in_class = false;
                } else if bytes[i] == b'/' && !in_class {
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    break;
                }
                push_char(src, &mut i, &mut out, &mut prev_sig);
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            push_char(src, &mut i, &mut out, &mut prev_sig);
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    if i < bytes.len() {
                        push_char(src, &mut i, &mut out, &mut prev_sig);
                    }
                    continue;
                }
                let done = bytes[i] == quote;
                push_char(src, &mut i, &mut out, &mut prev_sig);
                if done {
                    break;
                }
            }
            continue;
        }
        if b == b'`' {
            push_char(src, &mut i, &mut out, &mut prev_sig);
            loop {
                if i >= bytes.len() {
                    break;
                }
                if bytes[i] == b'\\' {
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    if i < bytes.len() {
                        push_char(src, &mut i, &mut out, &mut prev_sig);
                    }
                    continue;
                }
                if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    template_brace_stack.push(1);
                    break;
                }
                let done = bytes[i] == b'`';
                push_char(src, &mut i, &mut out, &mut prev_sig);
                if done {
                    break;
                }
            }
            continue;
        }
        if let Some(top) = template_brace_stack.last_mut() {
            if b == b'{' {
                *top += 1;
            } else if b == b'}' {
                *top -= 1;
                if *top == 0 {
                    template_brace_stack.pop();
                    push_char(src, &mut i, &mut out, &mut prev_sig);
                    // 回到外層 template literal 繼續吃到下一個 `${` 或 `` ` ``
                    loop {
                        if i >= bytes.len() {
                            break;
                        }
                        if bytes[i] == b'\\' {
                            push_char(src, &mut i, &mut out, &mut prev_sig);
                            if i < bytes.len() {
                                push_char(src, &mut i, &mut out, &mut prev_sig);
                            }
                            continue;
                        }
                        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                            push_char(src, &mut i, &mut out, &mut prev_sig);
                            push_char(src, &mut i, &mut out, &mut prev_sig);
                            template_brace_stack.push(1);
                            break;
                        }
                        let done = bytes[i] == b'`';
                        push_char(src, &mut i, &mut out, &mut prev_sig);
                        if done {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        push_char(src, &mut i, &mut out, &mut prev_sig);
    }
    out
}

fn collect_app_namespace_files() -> Vec<(String, String)> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src");
    let mut files = Vec::new();
    let app_js = base.join("app.js");
    files.push((
        "app/src/app.js".to_string(),
        std::fs::read_to_string(&app_js)
            .unwrap_or_else(|e| panic!("讀不到 {}：{e}", app_js.display())),
    ));
    let app_dir = base.join("app");
    let mut entries: Vec<_> = std::fs::read_dir(&app_dir)
        .unwrap_or_else(|e| panic!("讀不到 {}：{e}", app_dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.extension().is_some_and(|ext| ext == "js") {
            let name = path.file_name().unwrap().to_string_lossy();
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("讀不到 {}：{e}", path.display()));
            files.push((format!("app/src/app/{name}"), text));
        }
    }
    files
}

fn skip_js_literal(bytes: &[u8], i: &mut usize) -> bool {
    let b = bytes[*i];
    if b == b'"' || b == b'\'' || b == b'`' {
        let quote = b;
        *i += 1;
        while *i < bytes.len() {
            if bytes[*i] == b'\\' {
                *i = (*i + 2).min(bytes.len());
                continue;
            }
            if bytes[*i] == quote {
                *i += 1;
                break;
            }
            *i += 1;
        }
        return true;
    }
    false
}

fn extract_app_exports(cleaned: &str, out: &mut BTreeSet<String>) {
    let assign_head = Regex::new(r"\bObject\.assign\s*\(\s*(?:window\.|root\.)?App\s*,\s*\{").unwrap();
    let prop_key_re = Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)\s*(?:$|:|\()").unwrap();

    for m in assign_head.find_iter(cleaned) {
        let bytes = cleaned.as_bytes();
        let mut i = m.end();
        let mut prop_start = i;
        let mut brace_depth = 1usize;
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;

        while i < bytes.len() && brace_depth > 0 {
            if skip_js_literal(bytes, &mut i) {
                continue;
            }
            match bytes[i] {
                b'{' => brace_depth += 1,
                b'}' => {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        let prop = cleaned[prop_start..i].trim();
                        if let Some(cap) = prop_key_re.captures(prop) {
                            out.insert(cap[1].to_string());
                        }
                        i += 1;
                        break;
                    }
                }
                b'(' => paren_depth += 1,
                b')' => paren_depth = paren_depth.saturating_sub(1),
                b'[' => bracket_depth += 1,
                b']' => bracket_depth = bracket_depth.saturating_sub(1),
                b',' if brace_depth == 1 && paren_depth == 0 && bracket_depth == 0 => {
                    let prop = cleaned[prop_start..i].trim();
                    if let Some(cap) = prop_key_re.captures(prop) {
                        out.insert(cap[1].to_string());
                    }
                    prop_start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
    }

    let direct_assign = Regex::new(r"\b(?:window\.|root\.)?App\.([A-Za-z_][A-Za-z0-9_]*)\s*=[^=]").unwrap();
    for cap in direct_assign.captures_iter(cleaned) {
        out.insert(cap[1].to_string());
    }
}

fn missing_app_exports(files: &[(String, String)]) -> (BTreeSet<String>, BTreeSet<String>, Vec<String>) {
    let mut defined: BTreeSet<String> = BTreeSet::new();
    let cleaned_files: Vec<(&str, String)> = files
        .iter()
        .map(|(name, src)| (name.as_str(), strip_js_comments(src)))
        .collect();

    for (_, cleaned) in &cleaned_files {
        extract_app_exports(cleaned, &mut defined);
    }

    let member_re = Regex::new(r"\b(?:window\.|root\.)?App\??\.([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let destruct_re = Regex::new(r"\{([^}]*)\}\s*=\s*(?:window\.|root\.)?App(?:[^.\w]|$)").unwrap();
    let ident_re = Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").unwrap();
    let mut referenced = BTreeSet::new();
    let mut missing = Vec::new();

    for (name, cleaned) in &cleaned_files {
        for cap in member_re.captures_iter(cleaned) {
            let member = cap[1].to_string();
            referenced.insert(member.clone());
            if !defined.contains(&member) {
                missing.push(format!("{name}: App.{member}"));
            }
        }
        for cap in destruct_re.captures_iter(cleaned) {
            for item in cap[1].split(',') {
                let key = item.split([':', '=']).next().unwrap().trim();
                if ident_re.is_match(key) {
                    referenced.insert(key.to_string());
                    if !defined.contains(key) {
                        missing.push(format!("{name}: {{ {key} }} = App"));
                    }
                }
            }
        }
    }

    (defined, referenced, missing)
}

#[test]
fn every_app_namespace_member_is_exported() {
    let (_, _, synth_missing) = missing_app_exports(&[
        (
            "inews-auto.js".into(),
            "// App.commentedOnly()\nawait App.runAutoPipeline();\nApp?.missingOpt?.();\nconst { missingDestruct = fallback } = window.App;\nconst url = \"https://example.com\";\n".into(),
        ),
        (
            "script-list.js".into(),
            "Object.assign(root.App, { nested: { a: 1, b: 2 }, helper() { return 'x,y'; }, initScriptList });".into(),
        ),
    ]);
    assert_eq!(
        synth_missing,
        vec![
            "inews-auto.js: App.runAutoPipeline",
            "inews-auto.js: App.missingOpt",
            "inews-auto.js: { missingDestruct } = App",
        ]
    );

    let files = collect_app_namespace_files();
    assert!(files.len() >= 9, "app/src 拆檔後至少應有 app.js 與 8 支模組，只找到 {}", files.len());
    let (defined, referenced, missing) = missing_app_exports(&files);
    assert!(defined.len() > 50, "Object.assign(App, ...) 匯出數過少（{}）", defined.len());
    assert!(referenced.len() > 50, "App.* 呼叫數過少（{}）", referenced.len());
    assert!(
        missing.is_empty(),
        "前端模組呼叫了未匯出到 App 的成員（會造成 runtime TypeError / undefined）：{missing:?}\n\
         請確認該函式已加入對應模組的 Object.assign(App, {{ ... }})。"
    );
}
