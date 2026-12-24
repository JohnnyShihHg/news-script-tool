use super::*;
use crate::config::PunctuationConfig;

fn cfg() -> PunctuationConfig {
    PunctuationConfig::default()
}

#[test]
fn quotes_pair_alternating() {
    let r = normalize(r#"合成車主控新車異常"烤漆.換把手""#, &cfg());
    assert_eq!(r.text, "合成車主控新車異常「烤漆、換把手」");
    assert!(r.warnings.is_empty());
}

#[test]
fn odd_quote_count_warns() {
    let r = normalize(r#"開頭"沒收尾"#, &cfg());
    assert_eq!(r.text, "開頭「沒收尾");
    assert_eq!(r.warnings.len(), 1);
}

#[test]
fn dot_between_words_becomes_enumeration_mark() {
    let r = normalize("SUP.海釣.烤肉", &cfg());
    assert_eq!(r.text, "SUP、海釣、烤肉");
}

#[test]
fn dot_after_number_before_word_becomes_enumeration_mark() {
    let r = normalize("至少111死.逾千棟房受損", &cfg());
    assert_eq!(r.text, "至少111死、逾千棟房受損");
}

#[test]
fn titles_keep_their_dots_by_default_but_other_rules_still_apply() {
    let r = normalize_title(r#"SUP.海釣."烤肉""#, &cfg());
    assert_eq!(r.text, "SUP.海釣.「烤肉」");
    let on = PunctuationConfig { title_dot_to_enumeration: true, ..cfg() };
    assert_eq!(normalize_title("SUP.海釣", &on).text, "SUP、海釣");
}

#[test]
fn dot_between_digits_is_preserved() {
    let r = normalize("哥倫比亞7.4強震", &cfg());
    assert_eq!(r.text, "哥倫比亞7.4強震");
}

#[test]
fn halfwidth_symbols_become_fullwidth_but_letters_and_digits_stay_halfwidth() {
    let r = normalize("記者A:B(2026)!", &cfg());
    assert_eq!(r.text, "記者A：B（2026）！");
}

#[test]
fn url_is_fully_protected_from_all_transforms() {
    let r = normalize(
        "詳見 https://www.youtube.com/watch?v=PU7gRlGA7wE 謝謝收看",
        &cfg(),
    );
    assert_eq!(
        r.text,
        "詳見 https://www.youtube.com/watch?v=PU7gRlGA7wE 謝謝收看"
    );
}

#[test]
fn halfwidth_space_and_other_symbols_are_untouched() {
    let r = normalize("A B 100%-200 …完", &cfg());
    assert_eq!(r.text, "A B 100%-200 …完");
}
