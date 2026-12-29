//! End-to-end tests over the fixture folder.
//!
//! The fixtures are SYNTHETIC: same iNews field layout and production-block markup as
//! the real newsroom exports, but entirely invented content. Real scripts carry
//! unpublished copy, colleagues' names and internal identifiers -- several are marked
//! 勿上網 -- so they stay on local machines and out of this public repo. Regenerate or
//! extend them by hand; each file below is named for the parse path it covers.

use news_script_core::config::Config;
use news_script_core::model::Outcome;
use news_script_core::{format, import_files, pass_weather_without_body, process_text};

fn load_fixtures() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("txt") {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let bytes = std::fs::read(&path).unwrap();
            let text = news_script_core::parse::decode_and_normalize(&bytes);
            files.push((name, text));
        }
    }
    files
}

fn fixture<'a>(files: &'a [(String, String)], name: &str) -> (&'a str, &'a str) {
    files
        .iter()
        .find(|(n, _)| n == name)
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .unwrap_or_else(|| panic!("fixture {name} present"))
}

/// A former silent skip: in 解析失敗, still carrying its parsed entry with the
/// reason as the first warning, so it can be ticked on by hand.
fn assert_demoted(outcome: Outcome, why: &str) -> news_script_core::model::NewsEntry {
    match outcome {
        Outcome::ParseFailed { reason, entry, .. } => {
            assert!(reason.contains(why), "reason was {reason:?}");
            assert_eq!(entry.warnings.first(), Some(&reason));
            *entry
        }
        other => panic!("expected ParseFailed, got {other:?}"),
    }
}

#[test]
fn sample_folder_classifies_every_file_without_panicking() {
    let files = load_fixtures();
    assert!(files.len() >= 15, "expected the fixture set to cover every parse path");
    let cfg = Config::default();
    let summary = import_files(&files, &cfg);

    // Every file must land in exactly one bucket -- nothing is dropped silently any
    // more. Running the
    // whole set through without panicking round-trips the entire pipeline.
    assert!(summary.passed.len() >= 5, "expected several SOT/短sot entries to pass");
    assert!(!summary.filtered.is_empty(), "expected BS/SO to be filtered");
    assert!(!summary.needs_manual.is_empty(), "expected the TEL fixture to need manual content");
    assert!(!summary.unknown.is_empty(), "expected the unknown-style fixture to be flagged");
}

#[test]
fn sot_sample_produces_expected_four_line_output() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成焦點報導1800.txt");
    let cfg = Config::default();
    let entry = match process_text(name, text, &cfg) {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    };
    assert_eq!(entry.slug, "合成焦點報導1800");
    assert_eq!(entry.style, "SOT");
    assert_eq!(entry.time, "10:57:44");
    assert_eq!(entry.group, "生");
    assert!(entry.title.contains("合成測試標題"), "title was {:?}", entry.title);
    assert!(entry.body.starts_with("這是合成測試用的內文第一段"), "body was {:?}", entry.body);

    let rendered = format::format_entry(&entry, &cfg.output);
    assert_eq!(rendered.lines().next().unwrap(), "合成焦點報導1800 SOT 10:57:44 生");
}

#[test]
fn lowercase_t2_and_blank_group_are_handled() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成短稿快訊0600.txt");
    let cfg = Config::default();
    let entry = match process_text(name, text, &cfg) {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    };
    assert_eq!(entry.style, "短sot", "style must not be upper-cased");
    assert_eq!(entry.group, "");
    assert!(entry.title.contains("合成短稿標題"), "title was {:?}", entry.title);

    // A blank group must not leave a dangling separator on the header line.
    let head = format::format_entry(&entry, &cfg.output).lines().next().unwrap().to_string();
    assert_eq!(head, "合成短稿快訊0600 短sot 06:48:32");
}

#[test]
fn bs_style_with_inline_divider_is_filtered() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成濾除稿件0600.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::FilteredByStyle(e) => {
            assert_eq!(e.style, "bs");
            // The parsed content must come along, or a BS story that unexpectedly
            // needs to go out could not be rescued from the 已濾除 tab.
            assert!(!e.slug.is_empty(), "slug must survive filtering");
            assert!(!e.title.is_empty(), "title must survive filtering");
            assert!(!e.body.is_empty(), "body must survive filtering");
        }
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn a_source_credit_line_before_t2_does_not_fail_a_blocked_style_bs_script() {
    // Real example: [bar] (lowercase, fallback pattern) then a source-credit noise
    // line "#n自由時報" before the actual T2. BS is blocked by default, so this also
    // exercises FilteredByStyle carrying the full parsed entry for rescue.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成蛋價BS0900.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::FilteredByStyle(e) => {
            // Punctuation normalization fullwidths the ":" -- expected, unrelated to
            // the noise-skipping under test.
            assert_eq!(e.title, "產銷平衡 北市蛋商公會：這周蛋價不調漲");
        }
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn a_filtered_entry_is_normalized_exactly_like_a_passing_one() {
    // Rescuing only helps if the content is already cleaned up; a rescued entry must
    // not arrive as raw text that the user then has to fix by hand.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成濾除稿件0600.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::FilteredByStyle(e) => {
            assert!(!e.body.contains("==="), "inline dividers should be stripped: {}", e.body);
            assert_ne!(e.raw_body, "", "the pre-normalisation text is kept for the diff view");
        }
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn so_style_is_filtered() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成濾除稿件SO0620.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::FilteredByStyle(e) => assert_eq!(e.style, "SO"),
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn sou_suffix_files_go_to_parse_failed_instead_of_vanishing() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成連線報導sou.txt");
    let cfg = Config::default();
    assert_demoted(process_text(name, text, &cfg), "SOU");
}

#[test]
fn tel_file_with_no_content_needs_manual_content_and_gets_prefixed_slug() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成連線報導1100.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::NeedsManualContent(entry) => assert_eq!(entry.slug, "TEL合成連線報導1100"),
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn empty_rundown_placeholder_goes_to_parse_failed_instead_of_vanishing() {
    let files = load_fixtures();
    let cfg = Config::default();
    for placeholder in ["TMP.txt", "=====CM1=======.txt", "下節預告1.txt", "話題人物.txt"] {
        let (name, text) = fixture(&files, placeholder);
        assert_demoted(process_text(name, text, &cfg), "節目結構");
    }
}

#[test]
fn blank_style_rows_keep_their_parsed_body_in_parse_failed() {
    let files = load_fixtures();
    // Carries body text but an empty 樣式 field. With the 時間標 rule off, a blank
    // style still means "probably not a news script", but the body is kept so a wrong
    // call costs one tick.
    let (name, text) = fixture(&files, "合成空白樣式0800.txt");
    let mut cfg = Config::default();
    cfg.filter.blank_style_timecode_pass = false;
    let entry = assert_demoted(process_text(name, text, &cfg), "樣式空白");
    assert!(!entry.body.is_empty(), "the parsed body must survive the demotion");

    // The slug ends in 0800, so by default it reads as a real story.
    match process_text(name, text, &Config::default()) {
        Outcome::Passed(e) => {
            assert_eq!(e.style, "");
            assert!(e.warnings.iter().any(|w| w.contains("時間標")), "{:?}", e.warnings);
        }
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn weather_style_scripts_with_only_plain_bar_cards_still_get_a_title() {
    // Weather rundowns carry no [BAR_..大] at all -- confirms the fallback pattern
    // reaches process_text end to end, not just parse_body in isolation.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成氣象無大字1045.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::Passed(e) => {
            // style LIVE is a breaking style (最新》prefix) and punctuation
            // normalization fullwidths the "!" -- both expected, unrelated to the
            // fallback-title feature under test.
            assert_eq!(e.title, "最新》本週天氣不穩！ 低壓帶盤據 慎防強對流發展");
        }
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn weather_script_with_no_content_after_the_block_is_written_anyway() {
    // Only [BAR] cards, no 稿頭內文 at all after >]. Since v0.3.11 a 氣象 slug is
    // written without a body (`no_body_pass_terms`).
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成氣象無稿頭1050.txt");
    let e = imported_pass(name, text, &Config::default());
    assert!(e.title.contains("本週天氣不穩"), "title was {:?}", e.title);
    assert_eq!(e.body, "");
    assert!(e.warnings.iter().any(|w| w.contains("slug 含「氣象」，沒有稿頭內文也寫入")), "{:?}", e.warnings);
    assert!(!e.warnings.iter().any(|w| w.contains("需人工補")), "{:?}", e.warnings);
}

#[test]
fn weather_script_with_no_content_needs_manual_content_when_the_rule_is_off() {
    // Mirrors the real shape reported by the user: only [BAR] cards, no 稿頭內文 at
    // all after >]. Must not be silently dropped -- the title was found fine, only
    // the body is missing.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成氣象無稿頭1050.txt");
    let mut cfg = Config::default();
    cfg.filter.no_body_pass_terms.clear();
    match process_text(name, text, &cfg) {
        Outcome::NeedsManualContent(e) => {
            assert!(e.title.contains("本週天氣不穩"), "title was {:?}", e.title);
            assert_eq!(e.body, "");
            assert!(e.warnings.iter().any(|w| w.contains("無稿頭內文")));
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn block_with_content_but_no_recognizable_title_tag_needs_manual_content_not_skipped() {
    // Distinguishes "the block has real cards but nothing this tool's patterns can
    // identify as a title" from a genuinely empty rundown placeholder -- both have no
    // title and no body, but only the latter is safe to skip silently.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成無標題無稿頭1055.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::NeedsManualContent(e) => {
            assert_eq!(e.title, "");
            assert_eq!(e.body, "");
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn blank_style_row_whose_slug_says_push_is_recovered_and_marked_latest() {
    let files = load_fixtures();
    // 樣式 is blank, but the slug carries 推播, so the row is a real push item rather
    // than rundown structure.
    let (name, text) = fixture(&files, "合成主播14推播.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::Passed(entry) => {
            assert_eq!(entry.style, "推播");
            assert!(entry.title.starts_with("最新》"), "got title {:?}", entry.title);
            assert!(
                entry.warnings.iter().any(|w| w.contains("依 slug 判定")),
                "the inference must be visible to the user, got {:?}",
                entry.warnings
            );
        }
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn blank_style_row_whose_editor_note_says_push_surfaces_instead_of_vanishing() {
    // A 稿標 row: 樣式 blank, slug says nothing, the only hint is 編輯備註. It used to
    // hit the rundown-structure skip and disappear without a trace -- no bucket, no
    // count, nothing to notice. The style stays blank on purpose (the remark is prose,
    // not a field), so the row lands in a bucket the user has to look at.
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成備註推播稿標.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::NeedsManualContent(e) => {
            assert_eq!(e.style, "", "the remark must not be promoted to a real 樣式");
            assert_eq!(e.title, "合成稿標標題 合成單位公布最新數據");
            assert!(
                e.warnings.iter().any(|w| w.contains("編輯備註含「推播」")),
                "the reason it was kept must be visible, got {:?}",
                e.warnings
            );
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn blank_style_row_with_push_in_the_note_and_a_real_body_lands_in_unknown_style() {
    let text = "編輯備註: 推播\n新聞名稱(標題): 合成記者稿標\n樣式:\n累積時間: 15:10:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n今天台北天氣炎熱。\n";
    let cfg = Config::default();
    match process_text("note.txt", text, &cfg) {
        Outcome::UnknownStyle(e) => {
            assert_eq!(e.style, "");
            assert_eq!(e.body, "今天台北天氣炎熱。");
            assert!(
                !e.title.starts_with("最新》"),
                "a remark must not earn the 最新》 prefix, got {:?}",
                e.title
            );
        }
        other => panic!("expected UnknownStyle, got {other:?}"),
    }
}

#[test]
fn blank_style_row_with_no_hint_anywhere_is_parsed_into_parse_failed() {
    // Genuine rundown structure (bumpers, sponsor spots) stays out of the normal
    // buckets, but lands in 解析失敗 fully parsed rather than vanishing.
    let text = "編輯備註: 攝影小王\n新聞名稱(標題): 合成片頭\n樣式:\n累積時間: 15:10:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n今天台北天氣炎熱。\n";
    let cfg = Config::default();
    let entry = assert_demoted(process_text("bumper.txt", text, &cfg), "樣式空白");
    assert_eq!(entry.slug, "合成片頭");
    assert!(entry.title.contains("合成標題"));
    assert_eq!(entry.body, "今天台北天氣炎熱。");
}

#[test]
fn blank_style_with_sl_in_the_slug_is_recovered_as_sl() {
    // `合成連宜蘭21SL` shape: 樣式 blank, the format only in the slug. Before SL was a
    // slug term this vanished without a trace.
    let text = "編輯備註: 攝助會塞半膜\n新聞名稱(標題): 合成連宜蘭21SL\n樣式:\n累積時間: 21:31:57\n組:\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成風雨持續有感\n>]\n合成颱風對台灣影響正是最明顯的時候。\n";
    let cfg = Config::default();
    match process_text("sl.txt", text, &cfg) {
        Outcome::Passed(e) => assert_eq!(e.style, "SL"),
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn blank_style_with_lianxian_in_the_slug_is_recovered_as_lianxian() {
    let text = "新聞名稱(標題): 合成宜蘭連線21\n樣式:\n累積時間: 21:31:57\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n合成內文。\n";
    let cfg = Config::default();
    match process_text("lx.txt", text, &cfg) {
        Outcome::Passed(e) => assert_eq!(e.style, "連線"),
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn blank_style_with_zhuan_at_the_start_of_the_slug_passes() {
    // 專 at the start names a 專題: it passes whatever the style (v0.3.2), but keeps
    // a note so the reason is visible on the card.
    let text = "新聞名稱(標題): 專合成長照調查\n樣式:\n累積時間: 18:10:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n合成內文。\n";
    let cfg = Config::default();
    match process_text("zhuan.txt", text, &cfg) {
        Outcome::Passed(e) => {
            assert_eq!(e.style, "");
            assert!(e.warnings.iter().any(|w| w.contains("以「專」開頭")), "{:?}", e.warnings);
        }
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn blank_style_with_an_x5_video_id_is_recovered_as_sl() {
    // X5 is the camera code for an SL fake live hit; the slug here names no style.
    let text = "新聞名稱(標題): 合成宜蘭現場21\n樣式:\n累積時間: 21:31:57\n影像編號: 20261023-585-X5\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n合成內文。\n";
    let cfg = Config::default();
    match process_text("x5.txt", text, &cfg) {
        Outcome::Passed(e) => {
            assert_eq!(e.style, "SL");
            assert!(e.warnings.iter().any(|w| w.contains("影像編號")), "{:?}", e.warnings);
        }
        other => panic!("expected Passed, got {other:?}"),
    }
    // Only the whole last segment counts.
    let x15 = text.replace("-X5", "-X15");
    assert!(matches!(process_text("x15.txt", &x15, &cfg), Outcome::ParseFailed { .. }));
}

#[test]
fn slive_in_the_slug_is_not_mistaken_for_sl() {
    let text = "新聞名稱(標題): 合成記者會SLIVE\n樣式:\n累積時間: 21:31:57\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n合成內文。\n";
    let cfg = Config::default();
    match process_text("slive.txt", text, &cfg) {
        Outcome::Passed(e) => assert_eq!(e.style, "SLIVE"),
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn a_push_preview_note_is_filtered_rather_than_skipped() {
    // 「推播預告」 contains both terms. Keeping the row visible wins over the silent
    // skip, and the 預告 rule then puts it in 已濾除 -- unticked, but there to tick.
    let text = "編輯備註: 推播預告\n新聞名稱(標題): 合成記者稿標\n樣式:\n累積時間: 15:10:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n今天台北天氣炎熱。\n";
    let cfg = Config::default();
    match process_text("preview.txt", text, &cfg) {
        Outcome::FilteredByStyle(e) => {
            assert!(e.warnings.iter().any(|w| w.contains("預告")), "got {:?}", e.warnings);
        }
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn non_blank_unrecognized_style_with_no_title_tag_still_surfaces_as_a_failure() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成無標記失敗0900.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::ParseFailed { .. } => {}
        other => panic!("expected ParseFailed, got {other:?}"),
    }
}

#[test]
fn unknown_style_is_flagged_not_silently_dropped() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成未知樣式0700.txt");
    let cfg = Config::default();
    match process_text(name, text, &cfg) {
        Outcome::UnknownStyle(entry) => assert_eq!(entry.style, "未知樣式X"),
        other => panic!("expected UnknownStyle, got {other:?}"),
    }
}

#[test]
fn punctuation_normalization_survives_the_full_pipeline() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成標點測試0700.txt");
    let cfg = Config::default();
    let entry = match process_text(name, text, &cfg) {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    };
    assert!(entry.body.contains('，'), "halfwidth comma should become fullwidth");
    assert!(entry.body.contains("1.5"), "decimals must survive: {:?}", entry.body);
    assert!(
        entry.body.contains("https://example.com/a.b?c=1"),
        "URLs must be protected verbatim: {:?}",
        entry.body
    );
}

#[test]
fn a_blocked_style_with_no_body_is_filtered_not_left_in_manual_content() {
    // The blocklist used to be checked only for fully parsed entries, so a blocked
    // style with nothing to parse (發動畫, TIRO) piled up in 待補稿 instead.
    let files = load_fixtures();
    let mut cfg = Config::default();
    cfg.filter.blocked_styles.push("發動畫".into());
    cfg.filter.blocked_styles.push("TIRO".into());

    let (name, text) = fixture(&files, "合成氣象無稿頭1050.txt");
    let text = text.replace("樣式: LIVE", "樣式: 發動畫");
    match process_text(name, &text, &cfg) {
        Outcome::FilteredByStyle(e) => assert_eq!(e.style, "發動畫"),
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }

    // No title and no body either -- and a full-width style typed through an IME.
    let (name, text) = fixture(&files, "合成無標題無稿頭1055.txt");
    let style_line = text.lines().find(|l| l.starts_with("樣式:")).unwrap();
    let text = text.replace(style_line, "樣式: ＴＩＲＯ");
    match process_text(name, &text, &cfg) {
        Outcome::FilteredByStyle(e) => assert_eq!(e.style, "ＴＩＲＯ"),
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn push_row_with_blank_t2_and_format_only_body_needs_manual_content() {
    // The big BAR card is there but its T2 was never filled in, and everything after
    // `>]` is producer formatting with no actual script. Neither counts as content.
    let text = "新聞名稱(標題): 心喻14推播\n樣式:\n累積時間: 14:40:30\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2   \n>]\n\n..^_^\n##\nSOT IN\n\n";
    let cfg = Config::default();
    match process_text("push.txt", text, &cfg) {
        Outcome::NeedsManualContent(e) => {
            assert_eq!(e.style, "推播");
            assert_eq!(e.title, "");
            assert_eq!(e.body, "");
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn passed_body_is_output_on_a_single_line() {
    let text = "新聞名稱(標題): 換行測試1800\n樣式: SOT\n累積時間: 18:00:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_大]\nT2標題\n>]\n今天台北\n天氣炎熱\n\n民眾紛紛\n消暑。\n";
    let cfg = Config::default();
    match process_text("wrap.txt", text, &cfg) {
        Outcome::Passed(e) => assert_eq!(e.body, "今天台北天氣炎熱民眾紛紛消暑。"),
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn blank_t2_with_real_body_needs_manual_title_and_keeps_the_body() {
    let text = "新聞名稱(標題): 心喻14推播\n樣式:\n累積時間: 14:40:30\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2\n>]\n今天台北\n天氣炎熱。\n";
    let cfg = Config::default();
    match process_text("push.txt", text, &cfg) {
        Outcome::NeedsManualContent(e) => {
            assert_eq!(e.title, "");
            assert_eq!(e.body, "今天台北天氣炎熱。");
            assert!(e.warnings.iter().any(|w| w.contains("T2 空白")), "got {:?}", e.warnings);
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn sl_with_qia_note_is_judged_tel_and_keeps_its_style() {
    let make = |style: &str, note: &str| {
        format!(
            "編輯備註: {note}\n新聞名稱(標題): 合成電連1400\n樣式: {style}\n累積時間: 14:02:56\n組: 社\n\
             _______________________________________________________________\n\
             [<\n[BAR_大]\nT2合成標題\n>]\n合成內文。\n"
        )
    };
    let cfg = Config::default();
    let passed = |text: String| match process_text("tel.txt", &text, &cfg) {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    };
    let e = passed(make("SL", "掐1305"));
    assert_eq!(e.style, "SL", "帳面樣式不改");
    assert_eq!(e.tel_marker, "(TEL)");
    assert_eq!(e.slug, "合成電連1400", "slug 本身不加標記（比對文件用）");
    assert!(e.warnings.iter().any(|w| w.contains("判定為電連")), "got {:?}", e.warnings);
    assert_eq!(passed(make("SLIVE", "掐14:36")).tel_marker, "(TEL)");
    assert_eq!(passed(make("電連", "")).tel_marker, "(TEL)");
    let plain = passed(make("SL", "趕中"));
    assert_eq!(plain.tel_marker, "");
}

#[test]
fn editor_note_with_preview_term_is_filtered_even_when_style_passes() {
    let text = "編輯備註: 明天預告\n新聞名稱(標題): 預告測試1800\n樣式: SOT\n累積時間: 18:00:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_大]\nT2標題\n>]\n內文。\n";
    let cfg = Config::default();
    match process_text("preview.txt", text, &cfg) {
        Outcome::FilteredByStyle(e) => {
            assert_eq!(e.body, "內文。");
            assert!(e.warnings.iter().any(|w| w.contains("預告")), "got {:?}", e.warnings);
        }
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

/// Regression: the v0.1.9 Windows launch crash. A header written with full-width
/// colons and a Chinese noise line between the title tag and its T2 both used to slice
/// a byte index into the middle of a multi-byte character and panic -- and in a
/// `windows_subsystem = "windows"` release that panic surfaced as the app vanishing on
/// startup with no message at all.
#[test]
fn fullwidth_colon_and_chinese_noise_fixture_parses_instead_of_panicking() {
    let files = load_fixtures();
    let (name, text) = fixture(&files, "合成全形冒號1200.txt");
    let cfg = Config::default();
    let entry = match process_text(name, text, &cfg) {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    };
    assert_eq!(entry.slug, "合成全形冒號1200");
    assert_eq!(entry.style, "SOT");
    // The value keeps its own half-width colons: the separator is the earliest colon of
    // either width, not the first ASCII one.
    assert_eq!(entry.time, "12:00:15");
    assert_eq!(entry.group, "生");
    assert_eq!(entry.slug_marker, "(勿上網)");
    assert!(entry.title.contains("不該讓程式閃退"), "title was {:?}", entry.title);
}

/// A bad file in the middle of a batch must not cost the good ones on either side of
/// it -- the whole point of the per-file panic boundary in `import_files`.
#[test]
fn one_unparseable_file_does_not_take_the_rest_of_the_batch_with_it() {
    let files = load_fixtures();
    let cfg = Config::default();
    let (good_a, text_a) = fixture(&files, "合成焦點報導1800.txt");
    let (good_b, text_b) = fixture(&files, "合成全形冒號1200.txt");
    let batch = vec![
        (good_a.to_string(), text_a.to_string()),
        {
            let (bad, text) = fixture(&files, "合成無標記失敗0900.txt");
            (bad.to_string(), text.to_string())
        },
        (good_b.to_string(), text_b.to_string()),
    ];

    let summary = import_files(&batch, &cfg);
    assert_eq!(summary.passed.len(), 2, "both good scripts must still import");
    assert_eq!(summary.failed.len(), 1);
    match &summary.failed[0] {
        Outcome::ParseFailed { file_name, .. } => assert_eq!(file_name, "合成無標記失敗0900.txt"),
        other => panic!("expected ParseFailed, got {other:?}"),
    }
}

// --- v0.3.2 收錄規則 --------------------------------------------------------------

/// A synthetic script: header with the given slug / 樣式 / 編輯備註, a [BAR_最新大]
/// title card and a body.
fn script(slug: &str, style: &str, note: &str) -> String {
    format!(
        "編輯備註: {note}\n新聞名稱(標題): {slug}\n樣式: {style}\n累積時間: 18:10:00\n\
         _______________________________________________________________\n\
         [<\n[BAR_最新大]\nT2合成標題文字\n>]\n合成內文第一句。\n"
    )
}

fn outcome_of(slug: &str, style: &str, note: &str) -> Outcome {
    process_text("v032.txt", &script(slug, style, note), &Config::default())
}

fn passed(o: Outcome) -> news_script_core::model::NewsEntry {
    match o {
        Outcome::Passed(e) => e,
        other => panic!("expected Passed, got {other:?}"),
    }
}

#[test]
fn zhuan_prefixed_slugs_pass_whatever_the_style() {
    passed(outcome_of("專颱風整備1900", "BS", ""));
    passed(outcome_of("(寰)專油價戰1800", "", ""));
    passed(outcome_of("（寰）【二】專油價戰1800", "乾稿", ""));
    // Confirmed by the user: ordinary words starting with 專 pass too.
    passed(outcome_of("專機返台1800", "BS", ""));
    // Only the start counts.
    assert!(matches!(outcome_of("記者專訪", "BS", ""), Outcome::FilteredByStyle(_)));
}

#[test]
fn sou_and_preview_still_beat_the_zhuan_rule() {
    assert_demoted(outcome_of("專題SOU", "SOT", ""), "排除字尾");
    match outcome_of("專災後整備1900", "SOT", "預告") {
        Outcome::FilteredByStyle(e) => assert!(e.warnings.iter().any(|w| w.contains("預告"))),
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
}

#[test]
fn delayed_live_spellings_all_pass_with_the_latest_prefix() {
    for style in ["D-LIVE", "D LIVE", "DLIVE", "DL", "ｄ－ｌｉｖｅ", "直進"] {
        let e = passed(outcome_of("合成延遲連線1800", style, ""));
        assert!(e.title.starts_with("最新》"), "{style}: {:?}", e.title);
    }
}

#[test]
fn dianlian_passes_but_asks_for_a_check() {
    let e = passed(outcome_of("合成電話連線1800", "電聯", ""));
    assert!(e.warnings.iter().any(|w| w.contains("可回寫但請確認")), "{:?}", e.warnings);
}

#[test]
fn video_call_stays_unknown() {
    assert!(matches!(outcome_of("合成視訊訪問1800", "視訊", ""), Outcome::UnknownStyle(_)));
}

#[test]
fn style_d_is_read_from_the_slug() {
    match outcome_of("食安查油1000", "D", "") {
        Outcome::FilteredByStyle(e) => assert_eq!(e.style, "DRY"),
        other => panic!("expected FilteredByStyle, got {other:?}"),
    }
    let e = passed(outcome_of("可親連萬安DL10", "D", ""));
    assert_eq!(e.style, "DLIVE");
    assert!(e.title.starts_with("最新》"));
    // The note counts too.
    assert_eq!(passed(outcome_of("合成記者會1000", "D", "延遲10分")).style, "DLIVE");
}

#[test]
fn dry_and_promo_styles_are_filtered_not_unknown() {
    for style in ["乾稿", "乾", "DRY", "改BS", "SOBS", "PRO", "PROMO", "片頭"] {
        assert!(matches!(outcome_of("合成乾稿1800", style, ""), Outcome::FilteredByStyle(_)), "{style}");
    }
}

#[test]
fn blank_style_with_a_timecode_slug_passes_with_the_style_left_blank() {
    for slug in ["合成強風倒樹1800", "合成主播氣象2100(ok)", "合成颱風快報0930-1", "合成午夜2400"] {
        let e = passed(outcome_of(slug, "", ""));
        assert_eq!(e.style, "", "{slug}");
        assert!(e.warnings.iter().any(|w| w.contains("依 slug 時間標判定為新聞")), "{slug}: {:?}", e.warnings);
    }
}

#[test]
fn blank_style_structure_rows_stay_parse_failures() {
    for slug in ["==2200", "=算好2255進23", "主編：郁婷", "合成時間錯2575", "2200"] {
        assert_demoted(outcome_of(slug, "", ""), "節目結構");
    }
}

#[test]
fn a_blank_style_weather_slug_with_a_body_passes() {
    // 合成的氣象主播稿：樣式空白、slug 沒有時間標、編輯備註不是樣式詞（v0.3.9）。
    let text = "編輯備註: 內有參數\n新聞名稱(標題): 氣象主播-合成-二分\n樣式: \n累積時間: 18:43:22\n\
                _______________________________________________________________\n\
                [<\n[雙框_主播]\nT1合成主播\n\n[BAR_最新大]\nT2合成天氣標題\n>]\n\n今天合成的天氣內文。\n";
    let e = passed(process_text("weather.txt", text, &Config::default()));
    assert_eq!(e.style, "");
    assert_eq!(e.title, "合成天氣標題");
    assert!(e.warnings.iter().any(|w| w.contains("slug 含「氣象」且有內文")), "{:?}", e.warnings);
}

#[test]
fn a_blank_style_weather_slug_without_a_body_is_written_since_v0_3_11() {
    let text = "新聞名稱(標題): 氣象主播-合成-二分\n樣式: \n累積時間: 18:43:22\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成天氣標題\n>]\n";
    let e = imported_pass("weather.txt", text, &Config::default());
    assert_eq!((e.style.as_str(), e.title.as_str(), e.body.as_str()), ("", "合成天氣標題", ""));

    // 規則關掉就是 v0.3.9 的行為：沒內文的不算，當節目結構。
    let mut cfg = Config::default();
    cfg.filter.no_body_pass_terms.clear();
    assert_demoted(process_text("weather.txt", text, &cfg), "節目結構");
}

#[test]
fn a_weather_slug_like_the_1109_0900_one_is_written_without_a_body() {
    // 合成氣象0900 的樣子：樣式空白、slug 帶時間標、只有字卡。
    let text = "新聞名稱(標題): 合成氣象0900\n樣式: \n累積時間: 09:12:58\n\
                _______________________________________________________________\n\
                [<\n[BAR]\nT2合成天氣字卡\n>]\n";
    // 分類時先留在待補稿（App 要先補 0822 的氣象署內文），匯入流程最後才移到通過。
    assert!(matches!(process_text("w.txt", text, &Config::default()), Outcome::NeedsManualContent(_)));
    let e = imported_pass("w.txt", text, &Config::default());
    assert_eq!(e.body, "");
}

#[test]
fn a_weather_entry_whose_body_was_filled_in_is_written_too() {
    // 0822 氣象稿被 App 補上氣象署內文之後也自動寫入（v0.3.27，以前留在待補稿給人核對），
    // 「沒有稿頭內文也寫入」的記號拿掉。
    let text = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n累積時間: 08:22:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成天氣標題\n>]\n";
    let mut summary = import_files(&[("w.txt".to_string(), text.to_string())], &Config::default());
    if let Outcome::NeedsManualContent(e) = &mut summary.needs_manual[0] {
        e.body = "今、明合成天氣概況。".into();
    }
    pass_weather_without_body(&mut summary);
    assert_eq!((summary.passed.len(), summary.needs_manual.len()), (1, 0));
    let e = &summary.passed[0];
    assert_eq!(e.body, "今、明合成天氣概況。");
    assert!(!e.warnings.iter().any(|w| w.contains("沒有稿頭內文也寫入") || w.contains("需人工補")), "{:?}", e.warnings);
}

/// 匯入一個檔案、跑完「氣象稿沒內文也寫入」，它應該在通過。
fn imported_pass(name: &str, text: &str, cfg: &Config) -> news_script_core::model::NewsEntry {
    let mut summary = import_files(&[(name.to_string(), text.to_string())], cfg);
    pass_weather_without_body(&mut summary);
    assert_eq!(summary.passed.len(), 1, "needs_manual: {:?} filtered: {:?} failed: {:?}", summary.needs_manual, summary.filtered, summary.failed);
    summary.passed.remove(0)
}

#[test]
fn a_weather_slug_with_a_blocked_style_is_still_filtered() {
    let empty = "新聞名稱(標題): 合成氣象0900\n樣式: BS\n累積時間: 09:12:58\n\
                 _______________________________________________________________\n\
                 [<\n[BAR_最新大]\nT2合成天氣標題\n>]\n";
    assert!(matches!(process_text("w.txt", empty, &Config::default()), Outcome::FilteredByStyle(_)));
    let with_body = format!("{empty}\n今天合成的天氣內文。\n");
    assert!(matches!(process_text("w.txt", &with_body, &Config::default()), Outcome::FilteredByStyle(_)));
}

#[test]
fn a_zhuan_prefixed_weather_slug_passes_even_with_a_blocked_style() {
    // 「專」開頭不論樣式一律通過（force_pass_slug_prefixes）優先於 BS。
    let empty = "新聞名稱(標題): 專合成氣象0900\n樣式: BS\n累積時間: 09:12:58\n\
                 _______________________________________________________________\n\
                 [<\n[BAR_最新大]\nT2合成天氣標題\n>]\n";
    let e = imported_pass("w.txt", empty, &Config::default());
    assert_eq!((e.style.as_str(), e.body.as_str()), ("BS", ""));
    let with_body = format!("{empty}\n今天合成的天氣內文。\n");
    passed(process_text("w.txt", &with_body, &Config::default()));
    // 不認得的樣式也一樣。
    let odd = empty.replace("樣式: BS", "樣式: 怪樣式");
    imported_pass("w.txt", &odd, &Config::default());
}

#[test]
fn a_weather_slug_with_an_unknown_style_and_no_body_still_needs_a_human() {
    let text = "新聞名稱(標題): 合成氣象0900\n樣式: 怪樣式\n累積時間: 09:12:58\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成天氣標題\n>]\n";
    assert!(matches!(process_text("w.txt", text, &Config::default()), Outcome::NeedsManualContent(_)));
    let mut summary = import_files(&[("w.txt".to_string(), text.to_string())], &Config::default());
    pass_weather_without_body(&mut summary);
    assert_eq!((summary.passed.len(), summary.needs_manual.len()), (0, 1));
}

#[test]
fn a_timecode_slug_without_a_body_goes_to_needs_manual() {
    let text = "新聞名稱(標題): 合成強風倒樹1800\n樣式:\n累積時間: 18:10:00\n\
                _______________________________________________________________\n\
                [<\n[BAR_最新大]\nT2合成標題\n>]\n";
    assert!(matches!(process_text("t.txt", text, &Config::default()), Outcome::NeedsManualContent(_)));
}

#[test]
fn a_zhijin_story_passes_with_the_latest_prefix() {
    let e = passed(outcome_of("蔣萬安直進", "直進", ""));
    assert_eq!(e.title, "最新》合成標題文字");
}

#[test]
fn weather_without_title_stays_in_manual_review_even_after_pass_weather_without_body() {
    let cfg = Config::default();

    // 情境 1：沒標題、沒內文（有製作區字卡但找不到標題）→ 留在人工審查，不自動通過。
    let no_title_no_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n累積時間: 08:22:00\n\
        _______________________________________________________________\n\
        [<\n[主播_淑麗]\n>]\n";
    let mut s1 = import_files(&[("w1.txt".into(), no_title_no_body.into())], &cfg);
    pass_weather_without_body(&mut s1);
    assert_eq!((s1.passed.len(), s1.needs_manual.len()), (0, 1), "沒標題沒內文應留人工審查");

    // 情境 2：沒標題（T2 空白）、但有稿頭內文 → 保留原內文並留在人工審查，不自動通過。
    let no_title_with_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n累積時間: 08:22:00\n\
        _______________________________________________________________\n\
        [<\n[BAR_最新大]\nT2   \n>]\n記者原稿頭天氣內文。\n";
    let mut s2 = import_files(&[("w2.txt".into(), no_title_with_body.into())], &cfg);
    pass_weather_without_body(&mut s2);
    assert_eq!((s2.passed.len(), s2.needs_manual.len()), (0, 1), "沒標題有內文應留人工審查");
    let Outcome::NeedsManualContent(e2) = &s2.needs_manual[0] else {
        panic!("expected NeedsManualContent");
    };
    assert_eq!(e2.title, "");
    assert_eq!(e2.body, "記者原稿頭天氣內文。");

    // 情境 3：有標題、沒內文 → 維持自動寫入（移入通過）。
    let with_title_no_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n累積時間: 08:22:00\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成氣象標題\n>]\n";
    let mut s3 = import_files(&[("w3.txt".into(), with_title_no_body.into())], &cfg);
    pass_weather_without_body(&mut s3);
    assert_eq!((s3.passed.len(), s3.needs_manual.len()), (1, 0), "有標題沒內文維持自動寫入");
    assert_eq!(s3.passed[0].title, "【淑麗氣象】合成氣象標題");
}
