use super::*;

fn entry(slug: &str, id: &str, air: &str) -> SearchEntry {
    SearchEntry {
        slug: slug.into(),
        id: id.into(),
        version: "6AEF0001".into(),
        style: "SOT".into(),
        air_time: air.into(),
        updated: "2026-11-11 09:00:00".into(),
    }
}

fn day() -> SearchDay {
    let mut d = SearchDay { date: "2026-11-11".into(), ..Default::default() };
    d.merge("0100", vec![entry("深夜合成稿0100", "A:1", "01:05:00")]);
    d.merge(
        "0900",
        vec![entry("合成氣象0900", "B:1", "09:12:58"), entry("ＳＯＴ全形合成0900", "B:2", ""), entry("(寰)合成國際0900", "B:3", "")],
    );
    d.merge("1200", vec![SearchEntry { style: "LIVE".into(), ..entry("合成氣象1200", "C:1", "12:30:00") }]);
    d
}

/// 02:00 分界：0100 是播出日的最後。
fn order(show: &str) -> i64 {
    let n: i64 = show.parse().unwrap_or(0);
    (n - 200).rem_euclid(2400)
}

#[test]
fn finds_by_substring_in_broadcast_day_order_with_air_time() {
    let hits = search_slugs(&day(), "氣象", order);
    let got: Vec<(&str, &str, &str)> = hits.iter().map(|h| (h.show.as_str(), h.slug.as_str(), h.air_time.as_str())).collect();
    assert_eq!(got, [("0900", "合成氣象0900", "09:12:58"), ("1200", "合成氣象1200", "12:30:00")]);
    assert_eq!(hits[1].style, "LIVE");
    assert_eq!(hits[0].id, "B:1");
}

#[test]
fn all_terms_must_match_and_width_and_case_do_not_matter() {
    assert_eq!(search_slugs(&day(), "氣象 1200", order).len(), 1);
    assert_eq!(search_slugs(&day(), "sot 全形", order)[0].slug, "ＳＯＴ全形合成0900");
    assert_eq!(search_slugs(&day(), "（寰）", order)[0].slug, "(寰)合成國際0900");
}

#[test]
fn the_late_night_show_comes_last_and_an_empty_query_finds_nothing() {
    assert_eq!(search_slugs(&day(), "合成", order).last().unwrap().show, "0100");
    assert!(search_slugs(&day(), "   ", order).is_empty());
}

#[test]
fn a_story_is_updated_in_place_and_keeps_its_air_time_when_this_round_has_none() {
    let mut d = day();
    d.merge("0900", vec![SearchEntry { version: "6AEF0002".into(), ..entry("合成氣象0900", "B:1", "") }]);
    let s = &d.shows["0900"][0];
    assert_eq!((s.version.as_str(), s.air_time.as_str()), ("6AEF0002", "09:12:58"));
    assert_eq!(d.shows["0900"].len(), 3, "同一則稿不重複");
    // slug 改了但 ID 一樣：還是同一則。
    d.merge("0900", vec![entry("合成氣象改名0900", "B:1", "09:13:30")]);
    assert_eq!((d.shows["0900"][0].slug.as_str(), d.shows["0900"].len()), ("合成氣象改名0900", 3));
    let back = SearchDay::from_json(&d.to_json()).unwrap();
    assert_eq!(back, d);
}

#[test]
fn todays_earlier_shows_come_from_the_rundown_file() {
    use crate::rundown::{RundownDay, RundownStory};
    let mut rundown = RundownDay::new("2026-11-11");
    let rec = |slug: &str, id: &str| RundownStory { slug: slug.into(), id: id.into(), style: "SOT".into(), ..Default::default() };
    // 0600 只在 rundown 檔；0900 兩邊都有同一則（ID 一樣）。
    rundown.merge("0600", vec![rec("早安合成0600", "Z:1")]);
    rundown.merge("0900", vec![rec("合成氣象0900", "B:1"), rec("只在舊檔0900", "B:9")]);
    let mut d = day();
    d.fill_from_rundown(&rundown);
    let hit = &search_slugs(&d, "早安", order)[0];
    assert_eq!((hit.show.as_str(), hit.air_time.as_str(), hit.version.as_str()), ("0600", "", ""));
    // 兩邊都有的不重複，而且留著搜尋紀錄那份（有播出時間）。
    let weather: Vec<_> = search_slugs(&d, "合成氣象0900", order);
    assert_eq!(weather.len(), 1);
    assert_eq!(weather[0].air_time, "09:12:58");
    assert_eq!(search_slugs(&d, "只在舊檔", order).len(), 1);
}

#[test]
fn a_story_moved_in_inews_shows_only_its_latest_version_in_that_show() {
    // 11/11 合成社福說明1500：1600 節次裡搬了 4 次，每次換 ID，搜出 5 筆。
    let mut d = SearchDay { date: "2026-11-11".into(), ..Default::default() };
    let moved = |id: &str, air: &str, updated: &str| SearchEntry {
        updated: updated.into(),
        ..entry("合成社福說明1500", id, air)
    };
    d.merge(
        "1600",
        vec![
            moved("X:1", "16:42:11", "2026-11-11 16:07:05"),
            moved("X:2", "16:40:05", "2026-11-11 16:09:36"),
            moved("X:3", "16:38:14", "2026-11-11 16:16:12"),
            moved("X:5", "16:38:13", "2026-11-11 16:38:12"),
            moved("X:4", "16:38:13", "2026-11-11 16:32:17"),
        ],
    );
    // 別的節次同 slug 照樣出現。
    d.merge("1700", vec![moved("Y:1", "17:05:00", "2026-11-11 17:00:00")]);
    let hits = search_slugs(&d, "合成社福", order);
    let got: Vec<(&str, &str)> = hits.iter().map(|h| (h.show.as_str(), h.id.as_str())).collect();
    assert_eq!(got, [("1600", "X:5"), ("1700", "Y:1")]);
    // 紀錄本身不刪。
    assert_eq!(d.shows["1600"].len(), 5);
}

#[test]
fn same_slug_with_the_same_update_time_shows_once() {
    let mut d = SearchDay { date: "2026-11-11".into(), ..Default::default() };
    d.merge("1600", vec![entry("同時間1600", "A:1", "16:00:00"), entry("同時間1600", "A:2", "16:01:00")]);
    let hits = search_slugs(&d, "同時間", order);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "A:2", "時間一樣留後面那筆");
}

#[test]
fn the_evening_window_includes_both_ends_and_only_the_latest_version() {
    let mut d = SearchDay { date: "2026-11-15".into(), ..Default::default() };
    let at = |slug: &str, id: &str, air: &str, updated: &str| SearchEntry {
        updated: updated.into(),
        ..entry(slug, id, air)
    };
    d.merge(
        "1800",
        vec![
            at("早一點1800", "A:1", "18:29:59", "2026-11-15 18:00:00"),
            at("剛好開始1800", "A:2", "18:30:00", "2026-11-15 18:00:00"),
            at("中間1800", "A:3", "19:00:10", "2026-11-15 18:00:00"),
            at("搬過1800", "A:4", "18:45:00", "2026-11-15 18:00:00"),
            at("搬過1800", "A:5", "18:50:00", "2026-11-15 18:20:00"),
            at("剛好結束1800", "A:6", "19:30:59", "2026-11-15 18:00:00"),
            at("晚一點1800", "A:7", "19:31:00", "2026-11-15 18:00:00"),
            at("沒有時間1800", "A:8", "", "2026-11-15 18:00:00"),
        ],
    );
    let picked = stories_in_window(&d, "18:30", "19:30");
    let got: Vec<(&str, &str)> = picked.iter().map(|(_, s)| (s.slug.as_str(), s.air_time.as_str())).collect();
    assert_eq!(
        got,
        [("剛好開始1800", "18:30:00"), ("搬過1800", "18:50:00"), ("中間1800", "19:00:10"), ("剛好結束1800", "19:30:59")]
    );
}

#[test]
fn evening_window_filtered_by_show_excludes_previous_show_overflow() {
    let mut d = SearchDay { date: "2026-12-28".into(), ..Default::default() };
    let at = |slug: &str, id: &str, air: &str, updated: &str| SearchEntry {
        updated: updated.into(),
        ..entry(slug, id, air)
    };
    d.merge(
        "1700",
        vec![
            at("合成甲1800", "P:1", "18:33:57", "2026-12-28 15:09:24"),
            at("合成乙1800", "P:2", "18:53:50", "2026-12-28 13:45:12"),
        ],
    );
    d.merge(
        "1800",
        vec![
            at("合成丙1800", "Q:1", "18:31:20", "2026-12-28 18:31:07"),
            at("合成乙1800", "Q:2", "19:21:53", "2026-12-28 19:20:33"),
        ],
    );
    // 不指定節次時維持舊行為（兩節都會出現）；指定 1800 時排除 1700 溢出的草稿
    assert_eq!(stories_in_window(&d, "18:30", "19:30").len(), 4);
    let only_1800 = stories_in_window_for_show(&d, "18:30", "19:30", Some("1800"));
    let got: Vec<(&str, &str, &str)> = only_1800
        .iter()
        .map(|(sh, s)| (sh.as_str(), s.slug.as_str(), s.air_time.as_str()))
        .collect();
    assert_eq!(
        got,
        [("1800", "合成丙1800", "18:31:20"), ("1800", "合成乙1800", "19:21:53")]
    );
}

#[test]
fn story_file_names_are_safe() {
    assert_eq!(story_file_name("0000ABCD:00001234", "00005678").as_deref(), Some("0000ABCD_00001234_00005678.nsml"));
    assert_eq!(story_file_name("../x:y", "1/2").as_deref(), Some("x_y_12.nsml"));
    assert_eq!(story_file_name("", "1"), None);
    assert_eq!(story_file_name("A:B", ""), None);
}
