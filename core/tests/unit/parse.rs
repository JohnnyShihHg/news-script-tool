use super::*;

#[test]
fn a_script_with_only_bar_latest_cards_takes_the_first_ones_title() {
    // Shape of a real live story: a [天標_LIVE大] sky banner (not BAR family, so
    // not a title) and four [BAR_最新] cards, no [BAR_..大] anywhere.
    let text = "[<\n[天標_LIVE大]\n\n[雙框_記者右]\nT1主播\nT2記者\n[BAR_最新]\nT2第一張標題\n[BAR_最新]\nT2第二張標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, fallback_tag, .. } => {
            assert_eq!(title.as_deref(), Some("第一張標題"));
            assert_eq!(fallback_tag.as_deref(), Some("[BAR_最新]"));
        }
        other => panic!("expected Extracted, got {other:?}"),
    }
}

#[test]
fn a_normal_big_bar_title_is_not_flagged_as_fallback() {
    let text = "[<\n[BAR_最新]\nT2分段字卡\n[BAR_最新大]\nT2真正標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, fallback_tag, .. } => {
            assert_eq!(title.as_deref(), Some("真正標題"));
            assert_eq!(fallback_tag, None);
        }
        other => panic!("expected Extracted, got {other:?}"),
    }
}

const TITLE_PATTERN: &str = r"^\[BAR_.*大\]$";
const FALLBACK_PATTERN: &str = r"^\[BAR(_[^\]]*)?\]$";

fn parse_body(text: &str, title_pattern: &str) -> BodyParse {
    super::parse_body(text, title_pattern, FALLBACK_PATTERN)
}

#[test]
fn header_preserves_all_fields_in_order() {
    let text = "序號: *03\n新聞名稱(標題): 合成烤漆糾紛1800\n樣式: SOT\n組: 生\n_______________________________________________________________\nbody here";
    let (header, consumed) = parse_header(text);
    assert_eq!(header.get("新聞名稱(標題)"), Some("合成烤漆糾紛1800"));
    assert_eq!(header.get("樣式"), Some("SOT"));
    assert_eq!(header.get("組"), Some("生"));
    assert_eq!(header.fields.len(), 4);
    assert_eq!(text.lines().nth(consumed).unwrap(), "body here");
}

#[test]
fn empty_group_field_parses_to_empty_string() {
    let text = "新聞名稱(標題): 氣象署講雨1100\n組: \n_______________________________________________________________\n";
    let (header, _) = parse_header(text);
    assert_eq!(header.get("組"), Some(""));
}

#[test]
fn title_tag_variant_bar_da_is_recognized() {
    let simple = "[<\n[BAR_大]\nT2標題文字\n>]\n內文";
    match parse_body(simple, TITLE_PATTERN) {
        BodyParse::Extracted { title, body, .. } => {
            assert_eq!(title.as_deref(), Some("標題文字"));
            assert_eq!(body, "內文");
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn title_tag_variant_bar_zuida_is_recognized() {
    let text = "[<\n[BAR_獨大]\nT2看環景錄影才知! 車主控新車\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("看環景錄影才知! 車主控新車"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn lowercase_t2_is_recognized() {
    let text = "[<\n[BAR_最新大]\nt2小寫標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("小寫標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn plain_bar_without_da_is_not_treated_as_title() {
    let text = "[<\n[BAR]\nT2分段字卡不是標題\n[BAR_最新大]\nT2真正標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("真正標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn t1_next_line_does_not_produce_a_title() {
    let text = "[<\n[BAR_大]\nT1不該被抓\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, body, .. } => {
            assert_eq!(title, None);
            assert_eq!(body, "內文");
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn blank_line_between_tag_and_t2_still_finds_the_title() {
    let text = "[<\n[BAR_獨大]\n\nT2天熱\"水蜜桃冰\"排翻\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("天熱\"水蜜桃冰\"排翻"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn whitespace_only_lines_between_tag_and_t2_are_also_skipped() {
    let text = "[<\n[BAR_大]\n   \n\t\nT2標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn blank_then_non_t2_line_still_yields_no_title() {
    let text = "[<\n[BAR_大]\n\nT1不該被抓\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title, None),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn inline_divider_lines_are_stripped_from_body() {
    let text = "[<\n[BAR_最新大]\nT2標題\n>]\n稿頭段落，===bs===\n後段內容";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { body, .. } => {
            assert_eq!(body, "稿頭段落，\n後段內容");
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn double_equals_inline_divider_is_also_stripped() {
    let text = "[<\n[BAR_最新大]\nT2標題\n>]\n前段\n==BS==\n後段";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { body, .. } => {
            assert_eq!(body, "前段\n後段");
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn no_open_bracket_at_all_is_no_production_block() {
    let text = "no production block here";
    assert_eq!(parse_body(text, TITLE_PATTERN), BodyParse::NoProductionBlock);
}

#[test]
fn missing_close_bracket_is_detected() {
    let text = "[<\n[BAR_大]\nT2標題\nno close here";
    assert_eq!(parse_body(text, TITLE_PATTERN), BodyParse::MissingClose);
}

// --- Fallback pattern: plain [BAR] cards, used only when no big-BAR tag exists ---

#[test]
fn fallback_pattern_finds_the_title_when_no_big_bar_tag_exists() {
    // Mirrors a real weather rundown: only plain [BAR] cards, never [BAR_..大].
    let text = "[<\n[主播_合成]\n\n\n[BAR]\nT2本週天氣不穩! 低壓帶盤據 慎防強對流發展\n[BAR]\nT2注意! 本週低壓帶影響 中南.東南部注意大雨\n>]\n";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("本週天氣不穩! 低壓帶盤據 慎防強對流發展"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn lowercase_fallback_tag_is_recognized() {
    let text = "[<\n[bar]\nT2小寫標記也要認得\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("小寫標記也要認得"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn a_noise_line_before_t2_is_skipped_under_the_big_bar_pattern_too() {
    // The window scan is one shared function for both patterns, not a
    // fallback-only fix -- confirm a big-BAR tag also tolerates noise before T2.
    let text = "[<\n[BAR_獨大]\n#n合成通訊社\nT2大字標記下也要跳過雜訊行\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("大字標記下也要跳過雜訊行"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn a_noise_line_between_the_fallback_tag_and_t2_is_skipped() {
    // Real example: a source credit line sits between [bar] and its T2.
    let text = "[<\n[bar]\n#n自由時報\nT2產銷平衡 北市蛋商公會:這周蛋價不調漲\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("產銷平衡 北市蛋商公會:這周蛋價不調漲"));
        }
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn big_bar_tag_present_anywhere_disables_the_fallback_entirely() {
    // Even a plain [BAR] card earlier in the block must not win once a big-BAR tag
    // exists anywhere -- the fallback only activates when the primary pattern
    // matches nowhere in the whole block.
    let text = "[<\n[BAR]\nT2不該被選中\n[BAR_最新大]\nT2真正標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("真正標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn anchor_name_block_is_never_mistaken_for_a_title_even_via_fallback() {
    // [雙框_記者右] carries a real T2 (the anchor's name), but it must never be
    // picked up -- neither pattern matches that tag, by design.
    let text = "[<\n[雙框_記者右]\nT1合成主播甲\nT2合成記者乙\n\n[BAR]\nT2真正的新聞標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("真正的新聞標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn empty_template_has_no_title_and_empty_body() {
    let text = "[<\n[BAR_大]\n\n[BAR]\nT2\n>]\n\n";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, body, .. } => {
            assert_eq!(title, None);
            assert_eq!(body, "");
        }
        other => panic!("unexpected {:?}", other),
    }
}

// --- UTF-8 boundary regressions (Windows startup crash, v0.1.9) ---
// Both of these used to panic on a byte-index slice landing inside a multi-byte
// character, which in a windows_subsystem="windows" release looks like a silent
// crash on launch.

#[test]
fn fullwidth_colon_in_header_is_parsed() {
    let text = "編輯備註：勿上網\n樣式：SL\n_______________________________________________________________\nbody";
    let (header, _) = parse_header(text);
    assert_eq!(header.get("編輯備註"), Some("勿上網"));
    assert_eq!(header.get("樣式"), Some("SL"));
}

#[test]
fn fullwidth_colon_key_keeps_a_halfwidth_colon_inside_its_value() {
    // The separator is the *earliest* colon of either width, not the first ASCII
    // one -- otherwise 累積時間 would come back as key "累積時間：07".
    let (header, _) = parse_header("累積時間：07:49:58\n");
    assert_eq!(header.get("累積時間"), Some("07:49:58"));
}

#[test]
fn header_mixes_both_colon_widths_across_lines() {
    let text = "序號: *03\n新聞名稱(標題)：合成測試稿1000\n樣式: SOT\n組：生\n";
    let (header, _) = parse_header(text);
    assert_eq!(header.get("序號"), Some("*03"));
    assert_eq!(header.get("新聞名稱(標題)"), Some("合成測試稿1000"));
    assert_eq!(header.get("樣式"), Some("SOT"));
    assert_eq!(header.get("組"), Some("生"));
}

#[test]
fn fullwidth_colon_without_a_following_space_is_parsed() {
    let (header, _) = parse_header("編輯備註：勿上網\n編輯備註2： 勿上網\n");
    assert_eq!(header.get("編輯備註"), Some("勿上網"));
    assert_eq!(header.get("編輯備註2"), Some("勿上網"));
}

#[test]
fn a_chinese_noise_line_before_t2_is_skipped() {
    let text = "[<\n[BAR_某大]\n來源 中央社\nT2這才是真正標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title.as_deref(), Some("這才是真正標題")),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn chinese_noise_with_no_t2_at_all_yields_no_title() {
    let text = "[<\n[BAR]\n標題待補\n>]\n內文";
    match parse_body(text, FALLBACK_PATTERN) {
        BodyParse::Extracted { title, .. } => assert_eq!(title, None),
        other => panic!("unexpected {:?}", other),
    }
}

#[test]
fn multibyte_noise_of_any_kind_before_t2_is_skipped() {
    for noise in ["🎬 開場", "ＴＯＰ", "・來源", "來"] {
        let text = format!("[<\n[BAR_大]\n{noise}\nT2真正標題\n>]\n內文");
        match parse_body(&text, TITLE_PATTERN) {
            BodyParse::Extracted { title, .. } => {
                assert_eq!(title.as_deref(), Some("真正標題"), "noise was {noise}")
            }
            other => panic!("unexpected {:?} for noise {noise}", other),
        }
    }
}

#[test]
fn a_bare_t2_keeps_scanning_for_a_later_filled_one() {
    let text = "[<\n[BAR_大]\nT2\n來源 中央社\nT2後面這個才有標題\n>]\n內文";
    match parse_body(text, TITLE_PATTERN) {
        BodyParse::Extracted { title, .. } => {
            assert_eq!(title.as_deref(), Some("後面這個才有標題"))
        }
        other => panic!("unexpected {:?}", other),
    }
}
