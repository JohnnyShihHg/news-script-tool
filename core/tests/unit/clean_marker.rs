use super::*;

fn cfg() -> CleanConfig {
    CleanConfig::default()
}

#[test]
fn leading_control_run_is_stripped_but_the_sentence_survives() {
    let out = strip_body_markers(".^_^昨天早上6點多，一輛砂石車疑似掉落。", &cfg());
    assert_eq!(out, "昨天早上6點多，一輛砂石車疑似掉落。");
}

#[test]
fn trailing_hash_goes_but_the_full_stop_stays() {
    let out = strip_body_markers("連線記者 合成記者甲。##", &cfg());
    assert_eq!(out, "連線記者 合成記者甲。");
}

#[test]
fn real_content_with_english_and_digits_is_untouched() {
    // The one thing this pass must never do is eat script content.
    let out = strip_body_markers("花蓮和平林道2K處的邊坡，PM2.5濃度偏高，AI分析顯示。", &cfg());
    assert_eq!(out, "花蓮和平林道2K處的邊坡，PM2.5濃度偏高，AI分析顯示。");
}

#[test]
fn lines_made_only_of_symbols_or_english_notes_are_dropped_whole() {
    let out = strip_body_markers("第一段內文。\n##\nOK\n第二段內文。", &cfg());
    assert_eq!(out, "第一段內文。\n第二段內文。");
}

#[test]
fn blank_lines_between_paragraphs_are_preserved() {
    let out = strip_body_markers("第一段。\n\n第二段。", &cfg());
    assert_eq!(out, "第一段。\n\n第二段。");
}

#[test]
fn join_lines_collapses_body_onto_one_line() {
    assert_eq!(join_lines("今天台北\n天氣炎熱，\n\n民眾下載APP\n使用"), "今天台北天氣炎熱，民眾下載APP使用");
    assert_eq!(join_lines("新款iPhone\n17開賣"), "新款iPhone 17開賣");
}

#[test]
fn urls_keep_their_hash_and_dots() {
    let out = strip_body_markers("詳見 https://example.com/a.b#section 謝謝收看", &cfg());
    assert_eq!(out, "詳見 https://example.com/a.b#section 謝謝收看");
}

#[test]
fn a_line_that_is_only_a_url_survives_despite_having_no_chinese() {
    // drop_non_cjk_lines would otherwise eat it; the URL guard has to win.
    let out = strip_body_markers("第一段。\nhttps://example.com/watch?v=abc\n第二段。", &cfg());
    assert!(out.contains("https://example.com/watch?v=abc"), "got: {out}");
}

#[test]
fn leading_stray_punctuation_goes_but_prose_punctuation_stays() {
    // The reported case: producers open a paragraph with junk punctuation.
    assert_eq!(strip_body_markers("..早安你好", &cfg()), "早安你好");
    // Mid-sentence punctuation is untouchable -- no regex can tell a stray dot
    // from a real one, and editing prose that goes to air is worse than leaving
    // a stray mark in.
    assert_eq!(strip_body_markers("文.字之間的點不要動。", &cfg()), "文.字之間的點不要動。");
    assert_eq!(strip_body_markers("溫度1.5度今天很冷。", &cfg()), "溫度1.5度今天很冷。");
}

#[test]
fn each_switch_can_be_turned_off_independently() {
    let off = CleanConfig {
        strip_marker_symbols: false,
        drop_non_cjk_lines: false,
        strip_trailing_symbols: false,
    };
    let input = ".^_^內文。\n##\n結尾。##";
    assert_eq!(strip_body_markers(input, &off), input);
}
