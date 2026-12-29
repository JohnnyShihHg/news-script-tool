use super::*;

#[test]
fn slug_marker_matches_case_and_fullwidth_variants() {
    let cfg = AnnotationsConfig::default();
    assert_eq!(slug_marker("勿上yt", &cfg), "(勿上網)");
    assert_eq!(slug_marker("不PO網", &cfg), "(勿上網)");
    assert_eq!(slug_marker("勿上ＹＴ", &cfg), "(勿上網)");
    assert_eq!(slug_marker("可上yt", &cfg), "(可上網)");
}

#[test]
fn empty_prefix_does_not_disable_the_other_prefix() {
    let cfg = AnnotationsConfig { latest_prefix: String::new(), ..AnnotationsConfig::default() };
    assert_eq!(title_prefix("", "獨", "SOT", "新聞標題", &cfg), "獨家》");
    let cfg2 = AnnotationsConfig { exclusive_prefix: String::new(), ..AnnotationsConfig::default() };
    assert_eq!(title_prefix("", "", "LIVE", "新聞標題", &cfg2), "最新》");
}

fn f() -> FilterConfig {
    FilterConfig::default()
}

#[test]
fn full_width_entries_match_half_width_styles_both_ways() {
    let mut cfg = f();
    cfg.blocked_styles = vec!["ＴＩＲＯ".into(), "發動畫".into()];
    assert_eq!(classify_style("TIRO", &cfg), StyleClass::Blocked);
    assert_eq!(classify_style("tiro", &cfg), StyleClass::Blocked);
    assert_eq!(classify_style(" 發動畫 ", &cfg), StyleClass::Blocked);
    cfg.blocked_styles = vec!["TIRO".into()];
    assert_eq!(classify_style("ＴＩＲＯ", &cfg), StyleClass::Blocked);
}

#[test]
fn full_width_slug_suffix_still_excludes() {
    let mut cfg = f();
    cfg.excluded_slug_suffixes = vec!["ＳＯＵ".into(), " ".into()];
    assert!(is_excluded_slug("合成連線報導sou", &cfg));
    assert!(!is_excluded_slug("合成連線報導", &cfg), "a blank entry must not exclude everything");
}

#[test]
fn anchor_hour_push_slug_yields_the_push_style() {
    assert_eq!(style_from_slug("心喻14推播", &f()).as_deref(), Some("推播"));
}

#[test]
fn the_configured_term_is_returned_not_the_slug_text() {
    // Must line up with allowed_styles/latest_styles exactly, or classification
    // and the 最新》 prefix would both miss.
    let style = style_from_slug("心喻14推播", &f()).unwrap();
    assert!(f().allowed_styles.iter().any(|s| s == &style));
}

/// Real slug forms collected from the newsroom. The term can sit anywhere —
/// leading, trailing, or buried mid-string — so this is a plain substring test,
/// deliberately not a position or shape rule.
#[test]
fn every_real_world_push_slug_form_is_recognized() {
    for slug in [
        "欣怡推播14稿標",
        "禕呈推播稿標",
        "生活推播1020",
        "XX14推播",
        "XX推播預錄",
        "心喻14推播",
    ] {
        assert_eq!(style_from_slug(slug, &f()).as_deref(), Some("推播"), "missed {slug}");
    }
}

#[test]
fn a_push_script_slug_yields_the_push_style() {
    for slug in ["欣怡推稿標", "禕呈14推稿標", "推稿標生活"] {
        assert_eq!(style_from_slug(slug, &f()).as_deref(), Some("推播"), "missed {slug}");
    }
}

#[test]
fn an_aliased_term_with_a_blank_style_falls_back_to_the_term() {
    let mut cfg = f();
    cfg.slug_style_terms = vec!["推播=".into(), "＝SL".into()];
    assert_eq!(style_from_slug("心喻14推播", &cfg).as_deref(), Some("推播"));
    assert_eq!(style_from_slug("含冰排吃冰1800", &cfg), None);
}

#[test]
fn a_bare_push_character_does_not_match() {
    // 鬼月撿便宜14推 is a different kind of row; matching the single character 推
    // would sweep it in. Whole terms only.
    assert_eq!(style_from_slug("鬼月撿便宜14推", &f()), None);
}

#[test]
fn an_ordinary_slug_infers_nothing() {
    assert_eq!(style_from_slug("含冰排吃冰1800", &f()), None);
}

#[test]
fn an_empty_configured_term_never_matches_everything() {
    let mut cfg = f();
    cfg.slug_style_terms = vec!["  ".into()];
    assert_eq!(style_from_slug("含冰排吃冰1800", &cfg), None);
}
