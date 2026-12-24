use super::*;

fn refresh() -> Vec<String> {
    crate::config::MarkersConfig::default().refresh_keywords
}

/// 1800 節次：範圍 17:43:30 ～ 19:55:00。
fn row(slug: &str, time: &str) -> TimeRow {
    TimeRow {
        show: "1800".into(),
        slug: slug.into(),
        time: time.into(),
        nominal: 18 * 3600,
        start: 17 * 3600 + 43 * 60 + 30,
        end: 19 * 3600 + 55 * 60,
    }
}

fn doc(body: &str) -> String {
    format!("========1031========\n合成昨天1800 SOT 18:05:52\n========1101========\n{body}")
}

fn fix(body: &str, rows: &[TimeRow]) -> TimePlan {
    plan_time_corrections(&doc(body), "1101", rows, &refresh(), 10)
}

fn changes(p: &TimePlan) -> Vec<(String, String)> {
    p.corrections.iter().map(|c| (c.old_time.clone(), c.new_time.clone())).collect()
}

#[test]
fn a_line_in_the_same_show_takes_the_rundown_time() {
    let p = fix("合成掃街1800 SOT 18:05:52 社會\n標題", &[row("合成掃街1800", "18:01:51")]);
    assert_eq!(changes(&p), vec![("18:05:52".into(), "18:01:51".into())]);
    let c = &p.corrections[0];
    assert_eq!(c.line, 3);
    assert_eq!(c.line_text, "合成掃街1800 SOT 18:05:52 社會");
    assert_eq!(c.offset, "合成掃街1800 SOT ".encode_utf16().count());
}

#[test]
fn the_same_time_needs_no_correction() {
    let p = fix("合成掃街1800 SOT 18:01:51", &[row("合成掃街1800", "18:01:51")]);
    assert!(p.corrections.is_empty());
    assert!(p.skips.is_empty());
}

#[test]
fn a_prefixed_line_is_corrected_and_keeps_its_prefix() {
    let p = fix("UP 合成撞立院1800 SOT 18:07:58", &[row("合成撞立院1800", "18:03:57")]);
    assert_eq!(changes(&p), vec![("18:07:58".into(), "18:03:57".into())]);
    assert_eq!(p.corrections[0].offset, "UP 合成撞立院1800 SOT ".encode_utf16().count());
    let p = fix("(X)合成撞立院1800 SOT 18:07:58", &[row("合成撞立院1800", "18:03:57")]);
    assert_eq!(p.corrections.len(), 1);
}

#[test]
fn tab_separated_fullwidth_colons_keep_their_style() {
    let p = fix("合成占床1800\tSOT\t18：11：58", &[row("合成占床1800", "18:17:06")]);
    assert_eq!(changes(&p), vec![("18：11：58".into(), "18：17：06".into())]);
    assert_eq!(p.corrections[0].offset, "合成占床1800\tSOT\t".encode_utf16().count());
}

#[test]
fn a_compact_time_stays_compact() {
    let p = fix("合成占床1800 SOT 181158", &[row("合成占床1800", "18:17:06")]);
    assert_eq!(changes(&p), vec![("181158".into(), "181706".into())]);
}

#[test]
fn a_line_outside_the_show_range_is_another_airing() {
    // 1800 範圍從 17:43:30 開始：17:04:21 是 1700 那節的播出紀錄。
    let p = fix("合成砍倒地1800 SOT 17:04:21", &[row("合成砍倒地1800", "18:05:27")]);
    assert!(p.corrections.is_empty());
    assert_eq!(p.skips.len(), 1);
    assert!(p.skips[0].contains("範圍外"), "{:?}", p.skips);
}

#[test]
fn the_range_is_not_limited_to_the_hour() {
    let p = fix("合成晚段1800 SOT 18:56:00", &[row("合成晚段1800", "19:03:00")]);
    assert_eq!(changes(&p), vec![("18:56:00".into(), "19:03:00".into())]);
}

#[test]
fn a_story_moved_to_air_again_keeps_its_first_airing() {
    // 17:45 播完，編輯直接把同一列拖到 19:05 再播：文件那行是 17:45 那次的紀錄。
    let p = fix("合成挪稿1800 SOT 17:45:00", &[row("合成挪稿1800", "19:05:00")]);
    assert!(p.corrections.is_empty());
    assert!(p.skips[0].contains("差 80 分鐘，超過上限 10 分鐘"), "{:?}", p.skips);
    // 剛好 10 分鐘還算校正。
    let p = fix("合成挪稿1800 SOT 18:00:00", &[row("合成挪稿1800", "18:10:00")]);
    assert_eq!(p.corrections.len(), 1);
}

#[test]
fn a_refresh_line_is_never_corrected() {
    for prefix in ["(抓新)", "(19)", "(X/19)"] {
        let p = fix(&format!("{prefix}合成重貼1800 SOT 18:05:52"), &[row("合成重貼1800", "18:01:51")]);
        assert!(p.corrections.is_empty(), "{prefix}");
        assert!(p.skips[0].contains("抓新"), "{:?}", p.skips);
    }
}

#[test]
fn the_previous_day_is_never_corrected() {
    // doc() 前一天段落裡有 合成昨天1800 18:05:52，今天沒有。
    let p = fix("合成別則1800 SOT 18:00:00", &[row("合成昨天1800", "18:01:51")]);
    assert!(p.corrections.is_empty());
    assert!(p.skips.is_empty());
}

#[test]
fn no_today_divider_means_no_corrections() {
    let p = plan_time_corrections("========1031========\n合成掃街1800 SOT 18:05:52", "1101", &[row("合成掃街1800", "18:01:51")], &refresh(), 10);
    assert!(p.corrections.is_empty());
}

#[test]
fn two_rows_and_two_lines_pair_in_time_order() {
    let body = "合成雙1800 SOT 18:30:00\n標題\n合成雙1800 SOT 18:10:00\n標題";
    let p = fix(body, &[row("合成雙1800", "18:32:00"), row("合成雙1800", "18:12:00")]);
    let mut got = changes(&p);
    got.sort();
    assert_eq!(got, vec![("18:10:00".into(), "18:12:00".into()), ("18:30:00".into(), "18:32:00".into())]);
    let early = p.corrections.iter().find(|c| c.old_time == "18:10:00").unwrap();
    assert_eq!((early.line, early.ordinal), (5, 0));
}

#[test]
fn two_rows_and_one_line_are_left_alone() {
    let p = fix("合成雙1800 SOT 18:10:00", &[row("合成雙1800", "18:12:00"), row("合成雙1800", "18:32:00")]);
    assert!(p.corrections.is_empty());
    assert!(p.skips[0].contains("無法配對"), "{:?}", p.skips);
}

#[test]
fn a_longer_slug_sharing_the_prefix_is_a_different_story() {
    let p = fix("合成甲1800-1 SOT 18:05:52", &[row("合成甲1800", "18:01:51")]);
    assert!(p.corrections.is_empty());
}

#[test]
fn a_line_without_a_time_stops_that_slug_for_this_round() {
    let p = fix("合成甲1800 SOT\n合成甲1800 SOT 18:05:52", &[row("合成甲1800", "18:01:51")]);
    assert!(p.corrections.is_empty());
    assert!(p.skips[0].contains("找不到時間"), "{:?}", p.skips);
}

#[test]
fn the_midnight_show_compares_across_zero() {
    // 2400：範圍 23:55:00 ～ 隔天 01:00:00，時間軸以 24:00 為準。
    let r = TimeRow {
        show: "2400".into(),
        slug: "合成午夜2400".into(),
        time: "00:03:00".into(),
        nominal: 24 * 3600,
        start: 23 * 3600 + 55 * 60,
        end: 25 * 3600,
    };
    let p = fix("合成午夜2400 SOT 23:58:00", std::slice::from_ref(&r));
    assert_eq!(changes(&p), vec![("23:58:00".into(), "00:03:00".into())]);
    let p = fix("合成午夜2400 SOT 22:58:00", &[r]);
    assert!(p.corrections.is_empty(), "22:58 是 2200 的播出紀錄");
}

#[test]
fn a_single_digit_hour_is_kept_as_typed() {
    let mut r = row("合成早1800", "09:01:00");
    (r.nominal, r.start, r.end) = (9 * 3600, 8 * 3600 + 55 * 60, 10 * 3600);
    let p = fix("合成早1800 SOT 9:05:00", &[r.clone()]);
    assert_eq!(changes(&p), vec![("9:05:00".into(), "9:01:00".into())]);
    r.time = "10:01:00".into();
    r.end = 11 * 3600;
    let p = fix("合成早1800 SOT 9:58:00", &[r]);
    assert_eq!(changes(&p), vec![("9:58:00".into(), "10:01:00".into())]);
}

#[test]
fn a_new_time_must_hold_for_two_rounds() {
    let mut streaks = TimeStreaks::new();
    let body = "合成掃街1800 SOT 18:05:52";
    let round = |streaks: &mut TimeStreaks, time: &str| {
        let p = fix(body, &[row("合成掃街1800", time)]);
        stable_corrections(streaks, &p.corrections, 2)
    };
    assert_eq!(round(&mut streaks, "18:01:51").0.len(), 0, "first sighting waits");
    // 下一輪又變回文件的時間：沒有要改的，紀錄清掉。
    assert_eq!(round(&mut streaks, "18:05:52"), (vec![], 0));
    assert_eq!(round(&mut streaks, "18:01:51").1, 1, "starts counting again");
    let (ready, waiting) = round(&mut streaks, "18:01:51");
    assert_eq!((ready.len(), waiting), (1, 0));
    assert_eq!(ready[0].new_time, "18:01:51");
    // 換成另一個新時間就重來。
    assert_eq!(round(&mut streaks, "18:02:00").1, 1);
}

#[test]
fn a_vanished_row_changes_nothing() {
    let p = fix("合成掃街1800 SOT 18:05:52", &[]);
    assert_eq!(p, TimePlan::default());
}

#[test]
fn fullwidth_digits_stay_fullwidth() {
    let p = fix("合成全形1800 SOT １８：０５：５２", &[row("合成全形1800", "18:01:51")]);
    assert_eq!(changes(&p), vec![("１８：０５：５２".into(), "１８：０１：５１".into())]);
}

#[test]
fn hashtag_keyword_line_does_not_trigger_untimed_skip() {
    for kw_line in ["#合成甲1800 #台北", "  ＃合成甲1800 #台北"] {
        let body = format!("合成甲1800 SOT 18:05:52\n標題\n{kw_line}");
        let p = fix(&body, &[row("合成甲1800", "18:01:51")]);
        assert_eq!(changes(&p), vec![("18:05:52".into(), "18:01:51".into())], "{kw_line}");
        assert!(p.skips.is_empty(), "{kw_line}: {:?}", p.skips);
    }
}

#[test]
fn slug_immediately_followed_by_style_or_bracket_is_still_corrected() {
    let p = fix("合成甲1800(獨) 18:05:52", &[row("合成甲1800", "18:01:51")]);
    assert_eq!(changes(&p), vec![("18:05:52".into(), "18:01:51".into())]);
    for line in [
        "合成甲1800短sot 18:05:52",
        "合成甲1800SOT 18:05:52",
        "合成甲1800-1 SOT 18:05:52",
        "合成甲18002 SOT 18:05:52",
    ] {
        let p = fix(line, &[row("合成甲1800", "18:01:51")]);
        assert!(p.corrections.is_empty(), "{line}");
    }
}

#[test]
fn shorter_slug_does_not_correct_longer_slug_with_cjk_or_ascii_suffix() {
    let p = fix("合成大火延燒1800 SOT 18:04:00", &[row("合成大火", "18:06:00")]);
    assert!(p.corrections.is_empty(), "中文接續不應改到較長 slug");
    let p = fix("合成大火Live1800 SOT 18:04:00", &[row("合成大火", "18:06:00")]);
    assert!(p.corrections.is_empty(), "英文接續不應改到較長 slug");
}
