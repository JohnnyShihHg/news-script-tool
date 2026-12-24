use super::*;

fn refresh() -> Vec<String> {
    vec!["抓新".to_string()]
}

fn strip() -> Vec<String> {
    ["最新》", "獨家》", "(勿上網)", "(版權問題)", "(可上網)"].iter().map(|s| s.to_string()).collect()
}

// Two days in the doc, the same slugs reused across them, in the tool's own
// four-line write format (header, title, body, keywords).
const DOC: &str = "\
==========1025==========
合成主播氣象2100 SOT 21:05:00 生活
明天北部轉涼 早晚溫差大
合成昨日氣象內文。
氣象 轉涼

UP 合成強風倒樹1800 SOT 18:10:00 社會
最新》合成強風！路樹倒塌「壓車」
合成昨日強風內文。
強風 路樹

(抓新) 合成重貼新聞1800 SOT 18:30:00
合成重貼標題
合成內文。

合成路樹1800 SOT 18:40:00
==========1026==========
淑麗氣象0900 SOT 09:05:00 生活
今天各地回溫
合成今日內文。

合成直進稿 直進 16:00:00
";

fn days() -> DaySections {
    day_sections(DOC, "1026", "1025")
}

fn q<'a>(slug: &'a str, title: &'a str) -> EntryQuery<'a> {
    EntryQuery {
        slug,
        time: "",
        title,
        show: "",
        range: None,
        divider_position: crate::config::DividerPosition::Before,
    }
}

fn check(slug: &str, title: &str) -> MatchResult {
    match_in_days(q(slug, title), &days(), DOC, &refresh(), Some(&strip()))
}

#[test]
fn yesterdays_slug_with_a_different_title_is_new() {
    let r = check("合成主播氣象2100", "今晚雨勢趨緩 明起回暖");
    assert_eq!(r.status, MatchStatus::ToCut);
    assert_eq!(r.matched_line, None);
}

#[test]
fn yesterdays_story_with_the_same_title_is_a_rerun_already_uploaded() {
    // Only punctuation and the 最新》 prefix differ.
    let r = check("合成強風倒樹1800", "合成強風 路樹倒塌壓車");
    assert_eq!(r.status, MatchStatus::Removed);
    assert!(r.cross_day);
    assert_eq!(r.matched_line.as_deref(), Some("UP 合成強風倒樹1800 SOT 18:10:00 社會"));
}

#[test]
fn a_story_flagged_for_regrab_yesterday_is_written_again_today() {
    // (抓新) 前一天沒上，隔天自然要重抓：跟新稿一樣（v0.3.5）。
    let r = check("合成重貼新聞1800", "合成重貼標題");
    assert_eq!(r.status, MatchStatus::ToCut);
    assert_eq!(r.matched_line, None);
    assert!(!r.cross_day);
}

#[test]
fn yesterdays_unmarked_line_with_the_same_title_was_never_handled_so_it_is_written() {
    // 前一天 slug 前面沒標記＝還沒處理（v0.3.5）。
    let r = check("合成主播氣象2100", "明天北部轉涼，早晚溫差大");
    assert_eq!(r.status, MatchStatus::ToCut);
    assert_eq!(r.matched_line, None);
    assert!(!r.cross_day);
}

#[test]
fn yesterdays_hour_regrab_is_written_again_today() {
    let doc = "=====1028=====\n(19)合成抓節次1800 SOT 18:20:00\n抓節次標題\n=====1029=====\n";
    let d = day_sections(doc, "1029", "1028");
    let r = match_in_days(q("合成抓節次1800", "抓節次標題"), &d, doc, &refresh(), Some(&strip()));
    assert_eq!(r.status, MatchStatus::ToCut);
    assert!(!r.cross_day);
}

#[test]
fn slot_dividers_typed_with_equals_on_both_sides_do_not_cut_the_day() {
    // 2026/10/29 實測：1028 段落在 ====0900==== 被切斷，只讀到 132 行，跨天 0 則。
    let doc = "\
＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝
======0700
早上稿0700 SOT 07:05:00
早上標題

====0900====
九點稿0900 SOT 09:05:00
九點標題

====1300====
========22 2300
00 合成政壇圓夢2100 SOT 21:12:56 政治
合成嘉賓喊話圓夢行程 主持人：一定完成

＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝
====0900====
今天稿0900 SOT 09:01:00
";
    let d = day_sections(doc, "1029", "1028");
    let previous = d.previous.as_deref().unwrap();
    assert!(previous.contains("====0900===="));
    assert!(previous.contains("00 合成政壇圓夢2100"), "{previous}");
    assert!(!previous.contains("今天稿0900"));
    assert!(d.today.as_deref().unwrap().contains("今天稿0900"));
    assert_eq!(d.today_header.as_deref(), Some("＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝"));
    let r = match_in_days(q("合成政壇圓夢2100", "合成嘉賓喊話圓夢行程 主持人：一定完成"), &d, doc, &refresh(), Some(&strip()));
    assert_eq!(r.status, MatchStatus::Removed);
    assert!(r.cross_day);
}

#[test]
fn the_1028_reruns_reported_on_1029() {
    // 2026/10/29 實測：1028 晚上的重播在 1029 早上被當新稿寫進去。
    let doc = "\
＝＝＝＝＝＝＝＝＝＝＝＝1028＝＝＝＝＝＝＝＝＝＝＝＝＝
========1800
合成砸店案1800 SOT 18:20:00 社會
合成砸店事件 店員嚇壞

========22 2300
00 合成政壇圓夢2100 SOT 21:12:56 政治
合成嘉賓喊話圓夢行程 主持人：一定完成
合成內文。

========0000
＝＝＝＝＝＝＝＝＝＝＝＝1029＝＝＝＝＝＝＝＝＝＝＝＝＝
";
    let d = day_sections(doc, "1029", "1028");
    assert!(d.previous.is_some());
    let rerun = match_in_days(q("合成政壇圓夢2100", "合成嘉賓喊話圓夢行程 主持人：一定完成"), &d, doc, &refresh(), Some(&strip()));
    assert_eq!(rerun.status, MatchStatus::Removed);
    assert!(rerun.cross_day);
    let unhandled = match_in_days(q("合成砸店案1800", "合成砸店事件 店員嚇壞"), &d, doc, &refresh(), Some(&strip()));
    assert_eq!(unhandled.status, MatchStatus::ToCut);
    assert_eq!(
        previous_day_lines("合成政壇圓夢2100", &d, &strip()),
        [("00 合成政壇圓夢2100 SOT 21:12:56 政治".to_string(), normalize_title("合成嘉賓喊話圓夢行程主持人一定完成", &strip()))]
    );
}

#[test]
fn without_a_title_on_either_side_only_today_counts() {
    assert_eq!(check("合成強風倒樹1800", "").status, MatchStatus::ToCut);
    // Yesterday's line is the last one of its day: no title under it.
    assert_eq!(check("合成路樹1800", "合成路樹").status, MatchStatus::ToCut);
}

#[test]
fn todays_section_decides_when_the_slug_is_there() {
    let r = check("淑麗氣象0900", "完全不同的標題");
    assert_eq!(r.status, MatchStatus::InDoc);
    assert!(!r.cross_day);
}

#[test]
fn a_hand_added_line_without_a_prefix_reads_as_already_in_the_doc() {
    // The user typed it in by hand after it never got written automatically.
    let r = check("合成直進稿", "最新》合成直進稿標題");
    assert_eq!(r.status, MatchStatus::InDoc);
    assert_eq!(r.matched_line.as_deref(), Some("合成直進稿 直進 16:00:00"));
}

#[test]
fn turning_cross_day_matching_off_ignores_yesterday() {
    let r = match_in_days(q("合成強風倒樹1800", "合成強風路樹倒塌壓車"), &days(), DOC, &refresh(), None);
    assert_eq!(r.status, MatchStatus::ToCut);
}

#[test]
fn a_missing_today_section_means_nothing_from_today_matches() {
    let d = day_sections(DOC, "1027", "1026");
    assert_eq!(d.today, None);
    assert!(d.has_dividers);
    assert_eq!(d.today_header.as_deref(), Some("==========1027=========="));
    // 淑麗氣象0900 is in 1026 (now the previous day) with this title, unmarked:
    // never handled, so it is written (v0.3.5).
    let r = match_in_days(q("淑麗氣象0900", "今天各地回溫"), &d, DOC, &refresh(), Some(&strip()));
    assert!(!r.cross_day);
    assert_eq!(r.status, MatchStatus::ToCut);
    let r = match_in_days(q("合成強風倒樹1800", "合成強風路樹倒塌壓車"), &day_sections(DOC, "1026", "1025"), DOC, &refresh(), Some(&strip()));
    assert!(r.cross_day);
}

#[test]
fn the_header_copies_the_last_dividers_shape() {
    let doc = "＝＝＝＝ 1025 ＝＝＝＝\n內容\n=====1026=====\n";
    assert_eq!(day_sections(doc, "1027", "1026").today_header.as_deref(), Some("=====1027====="));
    let wide = "＝＝＝＝ １０２６ ＝＝＝＝\n";
    assert_eq!(day_sections(wide, "1027", "1026").today_header.as_deref(), Some("＝＝＝＝ 1027 ＝＝＝＝"));
}

#[test]
fn a_doc_without_any_date_divider_falls_back_to_the_whole_doc() {
    let doc = "UP 合成強風倒樹1800 SOT\n";
    let d = day_sections(doc, "1026", "1025");
    assert!(!d.has_dividers);
    assert_eq!(d.today_header, None);
    let r = match_in_days(q("合成強風倒樹1800", ""), &d, doc, &refresh(), Some(&strip()));
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn title_normalization_drops_prefixes_markers_spaces_and_punctuation() {
    assert_eq!(
        normalize_title("最新》 合成強風！路樹倒塌「壓車」(勿上網)", &strip()),
        normalize_title("合成強風 路樹倒塌壓車", &strip())
    );
    assert_eq!(normalize_title("ＡＢＣ．測試，", &strip()), "abc測試");
}

#[test]
fn extract_and_merge_doc_titles_tracks_manual_edits_and_timestamps() {
    let sec = "\
==== 08 ====
00 合成氣象0822 LIVE 08:21:52
【合成氣象】最新》周末強冷空氣報到 各地降溫

合成內文段落。
氣象、冷氣團、降溫、降雨、東北季風

==== 12 ====
(抓新) 合成新聞1200 SOT 12:05:10
合成一般新聞標題

合成內文。
關鍵字一、關鍵字二、關鍵字三、關鍵字四、關鍵字五

合成缺標1205 SOT 12:06:00
詞一、詞二、詞三、詞四、詞五

合成半字1208 SOT 12:08:00
半
";
    let fresh = extract_doc_titles(sec);
    assert_eq!(fresh.len(), 2);
    assert_eq!(fresh[0].show_hour, "08");
    assert_eq!(fresh[0].header, "00 合成氣象0822 LIVE 08:21:52");
    assert_eq!(fresh[0].title, "【合成氣象】最新》周末強冷空氣報到 各地降溫");
    assert_eq!(fresh[1].show_hour, "12");
    assert_eq!(fresh[1].title, "合成一般新聞標題");

    let t1 = merge_doc_titles(&[], fresh.clone(), 1000);
    assert_eq!(t1[0].changed_at, 1000);
    assert_eq!(t1[1].changed_at, 1000);

    // 未改動時沿用原本 changed_at；僅第二則改標題時只更新第二則的 changed_at。
    let mut fresh2 = fresh;
    fresh2[1].title = "【專題】合成一般新聞標題改版".to_string();
    let t2 = merge_doc_titles(&t1, fresh2, 1050);
    assert_eq!(t2[0].changed_at, 1000);
    assert_eq!(t2[1].changed_at, 1050);
}
