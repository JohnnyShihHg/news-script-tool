use super::*;

fn markers() -> Vec<String> {
    crate::config::EveningConfig::default().no_online_markers
}

// Synthetic doc: two days, slot dividers, a messy fullwidth/tab divider, and the
// same slug on both days so the day boundary is what decides.
const DOC: &str = "\
========1016========
合成昨日新聞1200 SOT 12:00:00
合成跨日新聞1800 SOT 18:00:00
＝＝＝＝ 1017\t＝＝＝＝
(X)合成頂端清單0600\t短SOT
======1200
合成排隊新聞1200 SOT 12:06:50 生活
(勿上網)合成保固新聞1200 SOT 12:10:00
YH 合成已上傳新聞1200 SOT 12:20:00
（國際）合成外電新聞1200 SOT 12:30:00
(抓新) 合成重貼新聞1200 SOT 12:40:00
======1800
YH 合成跨日新聞1800 SOT 18:00:00
========1018========
合成明日新聞0600 SOT 06:00:00
";

fn section() -> String {
    date_section(DOC, "1017").expect("1017 section")
}

#[test]
fn section_stops_at_the_next_day_and_ignores_slot_dividers() {
    let s = section();
    assert!(s.contains("合成排隊新聞1200"));
    assert!(s.contains("======1800"), "slot dividers stay inside the day");
    assert!(!s.contains("合成昨日新聞1200"));
    assert!(!s.contains("合成明日新聞0600"));
}

#[test]
fn a_missing_day_is_none_not_an_empty_section() {
    assert_eq!(date_section(DOC, "1231"), None);
}

#[test]
fn a_time_slot_divider_is_not_a_date_divider() {
    assert_eq!(date_divider("======1200"), None);
    assert_eq!(date_divider("========0811========="), Some("0811".to_string()));
    // 有人把節次分隔線兩邊都打 =：只標整點的就是節次（v0.3.6）。
    for slot in ["====0900====", "====1500====", "========0000", "====2400====", "===1300==="] {
        assert_eq!(date_divider(slot), None, "{slot}");
    }
    assert_eq!(date_divider("＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝"), Some("1028".to_string()));
    assert_eq!(date_divider("=====1030====="), Some("1030".to_string()));
    assert_eq!(date_divider("=====1332====="), None);
}

#[test]
fn unprefixed_line_is_unclaimed_and_not_included() {
    let r = match_evening("合成排隊新聞1200", &section(), &markers());
    assert_eq!(r.status, EveningStatus::Unclaimed);
    assert_eq!(r.matched_line.as_deref(), Some("合成排隊新聞1200 SOT 12:06:50 生活"));
    for line in [
        "合成未領稿新聞1800 SOT",
        "   合成未領稿新聞1800 SOT",
        "　　合成未領稿新聞1800 SOT",
    ] {
        let m = match_evening("合成未領稿新聞1800", line, &markers());
        assert_eq!(m.status, EveningStatus::Unclaimed, "{line:?}");
        assert_eq!(m.matched_line.as_deref(), Some(line.trim()), "{line:?}");
    }
}

#[test]
fn last_matching_line_wins_between_unclaimed_and_uploaded() {
    let claimed_later = "合成重寫新聞1800 SOT\nYH 合成重寫新聞1800 SOT\n";
    assert_eq!(match_evening("合成重寫新聞1800", claimed_later, &markers()).status, EveningStatus::Hit);
    let unclaimed_later = "YH 合成重寫新聞1800 SOT\n合成重寫新聞1800 SOT\n";
    assert_eq!(match_evening("合成重寫新聞1800", unclaimed_later, &markers()).status, EveningStatus::Unclaimed);
}

#[test]
fn uploaded_codes_stay_selectable_for_a_rerun() {
    // A 1200 story re-run at 1800 already carries its uploaded prefix.
    assert_eq!(match_evening("合成已上傳新聞1200", &section(), &markers()).status, EveningStatus::Hit);
    for line in [
        "00 合成重播新聞1200 SOT",
        "UP 合成重播新聞1200 SOT",
        "03 合成重播新聞1200 SOT",
        "**合成重播新聞1200 SOT",
        "** 合成重播新聞1200 SOT",
        "＊＊合成重播新聞1200 SOT",
    ] {
        assert_eq!(match_evening("合成重播新聞1200", line, &markers()).status, EveningStatus::Hit, "{line}");
    }
}

#[test]
fn any_bracketed_tag_means_it_never_went_online() {
    for line in [
        "(YT)合成平台新聞1800 SOT",
        "（ＹＴ）合成平台新聞1800 SOT",
        "(x/threads) 合成平台新聞1800 SOT",
        "【勿上網】合成平台新聞1800 SOT",
        "(AP)合成平台新聞1800 SOT",
        "（ANN）合成平台新聞1800 SOT",
    ] {
        assert_eq!(match_evening("合成平台新聞1800", line, &markers()).status, EveningStatus::NoOnline, "{line}");
    }
}

#[test]
fn a_grab_new_line_is_skipped_even_though_it_is_online() {
    assert_eq!(match_evening("合成重貼新聞1200", &section(), &markers()).status, EveningStatus::NoOnline);
    let fullwidth = "（抓新）合成重貼新聞1200 SOT";
    assert_eq!(match_evening("合成重貼新聞1200", fullwidth, &markers()).status, EveningStatus::NoOnline);
}

#[test]
fn do_not_publish_markers_are_not_online_including_fullwidth_brackets() {
    for slug in ["合成保固新聞1200", "合成外電新聞1200", "合成頂端清單0600"] {
        assert_eq!(match_evening(slug, &section(), &markers()).status, EveningStatus::NoOnline, "{slug}");
    }
}

#[test]
fn a_story_only_on_another_day_is_not_found() {
    let r = match_evening("合成昨日新聞1200", &section(), &markers());
    assert_eq!(r.status, EveningStatus::NotFound);
    assert_eq!(r.matched_line, None);
}

#[test]
fn a_slug_on_two_days_only_reads_the_chosen_one() {
    assert_eq!(match_evening("合成跨日新聞1800", &section(), &markers()).status, EveningStatus::Hit);
    let other = date_section(DOC, "1018").unwrap();
    assert_eq!(match_evening("合成跨日新聞1800", &other, &markers()).status, EveningStatus::NotFound);
}

#[test]
fn a_shorter_slug_does_not_match_a_longer_timecoded_slug_as_a_prefix() {
    // 沒有時間標的列（如改BS）不應因為前綴重疊就命中同名加 1800 的 SOT 稿。
    let line = "YH 合成流星報導1800 SOT 18:12:00 生活";
    let r = match_evening("合成流星報導", line, &markers());
    assert_eq!(r.status, EveningStatus::NotFound);
    assert_eq!(r.matched_line, None);
    // 時間標片段也不應誤中。
    assert_eq!(match_evening("合成流星報導18", line, &markers()).status, EveningStatus::NotFound);
    // 完整 slug 照常命中。
    assert_eq!(match_evening("合成流星報導1800", line, &markers()).status, EveningStatus::Hit);
    // 真的獨立出現（後面不是數字）仍會命中。
    assert_eq!(
        match_evening("合成流星報導", "YH 合成流星報導 改BS 18:13:00", &markers()).status,
        EveningStatus::Hit
    );
}
