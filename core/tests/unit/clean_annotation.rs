use super::*;
use crate::config::AnnotationsConfig;

fn ann() -> AnnotationsConfig {
    AnnotationsConfig::default()
}

#[test]
fn every_listed_do_not_publish_wording_collapses_to_one_label() {
    for note in [
        "勿上網", "勿上YT", "勿YT", "不上YT", "不上網", "不po網", "版權勿上",
        "不要上網", "勿網", "網勿",
    ] {
        assert_eq!(slug_marker(note, &ann()), "(勿上網)", "note was {note}");
    }
}

#[test]
fn copyright_and_cleared_wordings_collapse_to_their_own_labels() {
    for note in ["未授權", "不授權", "版權問題"] {
        assert_eq!(slug_marker(note, &ann()), "(版權問題)", "note was {note}");
    }
    for note in ["已授權", "授權可上", "可上YT", "可上網"] {
        assert_eq!(slug_marker(note, &ann()), "(可上網)", "note was {note}");
    }
}

#[test]
fn a_note_about_a_black_screen_is_not_mistaken_for_do_not_publish() {
    // 「切勿黑畫面」 appears in real scripts. Matching on the bare character 勿
    // would wrongly block it, so only the listed full terms count.
    assert_eq!(slug_marker("切勿黑畫面", &ann()), "");
}

#[test]
fn notes_with_no_publishing_instruction_produce_no_marker() {
    for note in ["", "即時訊10", "柯鳳儀 +說明框", "交12前"] {
        assert_eq!(slug_marker(note, &ann()), "", "note was {note:?}");
    }
}

#[test]
fn a_marker_is_found_inside_a_longer_note() {
    assert_eq!(slug_marker("版權問題 待確認", &ann()), "(版權問題)");
}

#[test]
fn exclusive_notes_seen_in_real_scripts_all_produce_the_exclusive_prefix() {
    for note in ["獨", "C獨主", "獨家 修標7千人"] {
        assert_eq!(title_prefix("", note, "SOT", "標題", &ann()), "獨家》", "note was {note}");
    }
}

#[test]
fn breaking_styles_produce_the_latest_prefix_case_insensitively() {
    for style in ["live", "LIVE", "slive", "SLIVE", "sl", "SL", "4G", "SNG", "推播", "連線", "旋風", "閃電", "海神"] {
        assert_eq!(title_prefix("", "", style, "標題", &ann()), "最新》", "style was {style}");
    }
}

#[test]
fn exclusive_wins_when_a_breaking_style_is_also_exclusive() {
    assert_eq!(title_prefix("", "獨", "LIVE", "標題", &ann()), "獨家》");
}

#[test]
fn an_ordinary_style_with_an_ordinary_note_gets_no_prefix() {
    assert_eq!(title_prefix("", "即時訊10", "SOT", "標題", &ann()), "");
}

#[test]
fn a_title_a_producer_already_prefixed_is_left_alone() {
    // Otherwise the headline reads 「最新》最新》…」.
    assert_eq!(title_prefix("", "", "LIVE", "最新》已經加過了", &ann()), "");
    assert_eq!(title_prefix("", "獨", "SOT", "獨家》已經加過了", &ann()), "");
    // Cross-case too: an exclusive whose title already says 最新》 gains nothing.
    assert_eq!(title_prefix("", "獨", "SOT", "最新》人工加的", &ann()), "");
}

#[test]
fn slug_title_prefix_wins_over_exclusive_and_latest_and_never_stacks() {
    for (slug, note, style) in [
        ("淑麗報氣象0643", "", "SOT"),
        ("淑麗報氣象0643", "", ""),
        ("淑麗報氣象0822", "", "LIVE"),
        ("淑麗報氣象0822", "獨", "LIVE"),
        ("（LIVE）淑麗氣象0722", "獨", "SL"),
    ] {
        assert_eq!(
            title_prefix(slug, note, style, "合成天氣概況", &ann()),
            "【淑麗氣象】",
            "slug={slug} note={note} style={style}"
        );
    }
    // 標題已有【淑麗氣象】不重複加；即使 slug 不含淑麗但標題已手寫【淑麗氣象】，也不再加最新》。
    assert_eq!(title_prefix("淑麗報氣象0643", "", "LIVE", "【淑麗氣象】合成標題", &ann()), "");
    assert_eq!(title_prefix("一般連線0800", "", "LIVE", "【淑麗氣象】人工加的", &ann()), "");
    // 標題已有獨家》或最新》也不再疊加【淑麗氣象】。
    assert_eq!(title_prefix("淑麗報氣象0822", "", "LIVE", "最新》人工加的", &ann()), "");

    // 格式不完整（缺少 =、左側空白、右側空白）一律略過，不誤套用到一般稿件。
    let malformed = AnnotationsConfig {
        slug_title_prefixes: vec!["淑麗".into(), "=【空詞】".into(), "淑麗=".into(), "  ".into()],
        ..AnnotationsConfig::default()
    };
    assert_eq!(title_prefix("淑麗報氣象0643", "", "SOT", "合成標題", &malformed), "");
    assert_eq!(title_prefix("一般新聞0900", "", "SOT", "合成標題", &malformed), "");
}

#[test]
fn process_text_adds_shuli_weather_prefix_with_and_without_body() {
    let cfg = crate::config::Config::default();

    // 1. 有內文：淑麗報氣象0643，標題含連字號與空白。
    let with_body = "新聞名稱(標題): 淑麗報氣象0643\n樣式: SOT\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成天氣-晴朗 溫暖舒適\n>]\n合成氣象內文說明。\n";
    match crate::process_text("w0643.txt", with_body, &cfg) {
        crate::model::Outcome::Passed(entry) => {
            assert_eq!(entry.title, "【淑麗氣象】合成天氣-晴朗 溫暖舒適");
        }
        other => panic!("expected Passed, got {other:?}"),
    }

    // 2. LIVE 無內文（走 NeedsManualContent 分支）：同樣要加【淑麗氣象】且不變最新》。
    let without_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成週末冷空氣報到\n>]\n";
    match crate::process_text("w0822.txt", without_body, &cfg) {
        crate::model::Outcome::NeedsManualContent(entry) => {
            assert_eq!(entry.title, "【淑麗氣象】合成週末冷空氣報到");
        }
        other => panic!("expected NeedsManualContent, got {other:?}"),
    }
}

#[test]
fn sl_or_slive_with_qia_in_the_note_is_tel_and_every_tel_style_gets_the_marker() {
    let f = FilterConfig::default();
    // SL／SLIVE＋掐（大小寫、全形不分；掐後面寫什麼都算）
    for (style, note) in [("SL", "掐1305"), ("sl", "掐14:36"), ("ＳＬ", "掐09 修標"), ("SLIVE", "掐1400"), ("slive", "掐電連")] {
        assert_eq!(tel_marker(style, note, &f), "(TEL)", "{style} {note}");
        assert!(is_tel_by_note(style, note), "{style} {note}");
    }
    // 原本的電連類樣式不管備註都加
    for style in ["TEL", "tel", "電連", "電聯"] {
        assert_eq!(tel_marker(style, "", &f), "(TEL)", "{style}");
    }
    // SL 沒掐、別的樣式有掐，都不算
    for (style, note) in [("SL", ""), ("SL", "預告245"), ("SO", "掐SO"), ("當SOT", "掐電連"), ("SOT", "掐13"), ("", "掐13")] {
        assert_eq!(tel_marker(style, note, &f), "", "{style} {note}");
    }
}
