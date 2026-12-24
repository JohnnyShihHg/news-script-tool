use super::*;

fn row(page: &str, title: &str, total: u32, hard: Option<u32>, floated: bool) -> RundownRow {
    RundownRow { floated, page: page.into(), title: title.into(), total, hard, styled: false, style: String::new() }
}

#[test]
fn durations_are_minutes_and_zero_padded_seconds() {
    assert_eq!(format_duration("116"), "1:56");
    assert_eq!(format_duration("0"), "0:00");
    assert_eq!(format_duration(""), "");
    assert_eq!(format_duration("3605"), "60:05");
}

#[test]
fn cume_time_is_seconds_of_day() {
    assert_eq!(format_cume("＠26932"), "07:28:52");
    assert_eq!(format_cume("@32100"), "08:55:00");
    assert_eq!(format_cume(""), "");
    assert_eq!(parse_hard_time("＠35400"), Some(35400));
}

#[test]
fn dates_are_taipei_local_time_without_month_or_day_padding() {
    assert_eq!(format_date("1775436877"), "2026/4/6 08:54:37");
    assert_eq!(format_date("0"), "1970/1/1 08:00:00");
    // 跨年：UTC 12/31 16:00 已經是台北的 1/1。
    assert_eq!(format_date("1767196800"), "2026/1/1 00:00:00");
    assert_eq!(format_date(""), "");
}

#[test]
fn html_entities_are_decoded_and_unknown_ones_kept() {
    assert_eq!(html_decode("A&amp;B &lt;x&gt; &quot;q&quot; &#20013;&#x6587;"), "A&B <x> \"q\" 中文");
    assert_eq!(html_decode("&bogus; &"), "&bogus; &");
}

#[test]
fn list_lines_parse_folders_and_stories() {
    let folder = parse_list_line("d--------- 1 d    27 Apr 30  2025 .SHOWS").unwrap();
    assert_eq!(folder.kind, ListKind::Folder);
    assert_eq!(folder.name, "SHOWS");
    assert!(!folder.floated);

    let story = parse_list_line("-f-------- 1 1     0 Oct 25 06:19  0000ABCD:00001234:00005678 訊息框\r").unwrap();
    assert_eq!(story.kind, ListKind::Story);
    assert!(story.floated);
    assert_eq!(story.name, "0000ABCD:00001234:00005678 訊息框");
    assert_eq!(story.story_key(), "0000ABCD:00001234");
    assert_eq!(story.version(), "00005678");
    assert_eq!(story.slug(), "訊息框");

    let plain = parse_list_line("---------- 1 1     0 Oct 25 06:19  0000ABCD:00001235:00005679 颱風 陽台掉1800").unwrap();
    assert!(!plain.floated);
    assert_eq!(plain.slug(), "颱風 陽台掉1800");
}

#[test]
fn a_list_keeps_rundown_order_and_skips_noise() {
    let text = "total 3\r\n\
        ---------- 1 1 0 Oct 25 06:19  0000000A:00000001:00000001 第一則\r\n\
        -f-------- 1 1 0 Oct 25 06:19  0000000A:00000002:00000001 框\r\n\
        ---------- 1 1 0 Oct 25 06:19  0000000A:00000003:00000001 第三則\r\n";
    let list = parse_list(text);
    assert_eq!(list.iter().map(|e| e.slug()).collect::<Vec<_>>(), ["第一則", "框", "第三則"]);
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn clock(h: u32, m: u32, sec: u32) -> u32 {
    h * 3600 + m * 60 + sec
}

fn styled(page: &str, title: &str, total: u32, hard: Option<u32>) -> RundownRow {
    RundownRow { floated: false, page: page.into(), title: title.into(), total, hard, styled: true, style: "SOT".into() }
}

/// 合成的一天，重現使用者用真實 rundown 量到的數據：
/// 0900 開始 08:55:00、結束 09:55:05（預備稿 颱風陽台掉1800 算出 09:55:05）；
/// 1100 結束 11:40:00（1200 第一個硬時間）；1200 播到 1400，中間有 CM 和報時列；
/// 1300 有列但沒有帶樣式的稿；1400 殘留舊稿，第一個硬時間 06:41（無效 → 13:55）。
fn day() -> HashMap<String, Vec<RundownRow>> {
    let mut d = HashMap::new();
    d.insert("0800".to_string(), vec![
        row("", "大片頭", 60, Some(clock(7, 55, 0)), false),
        styled("A1", "合成早安稿0800", 120, None),
        styled("=========", "=CM 3==", 300, Some(clock(8, 50, 0))),
        styled("C1", "合成預備稿0800", 60, None),
    ]);
    d.insert("0900".to_string(), vec![
        row("", "大片頭", 60, Some(clock(8, 55, 0)), false),
        styled("A1", "合成九點稿0900", 120, None),
        row("", "*CP1 下節預告一", 30, None, false),
        row("=====", "=COMMERCIAL 1==", 180, None, false),
        styled("B1", "合成第二則0900", 90, None),
        row("", "下節預告三 2則", 30, None, false),
        row("=========", "=CM 3==", 305, Some(clock(9, 50, 0)), false),
        row("", "版型框", 999, None, true),
        styled("A1", "颱風陽台掉1800", 127, None),
        styled("A2", "合成屋頂受損1800", 60, None),
    ]);
    d.insert("1000".to_string(), vec![
        row("", "! 09:55:05午安片頭", 10, Some(clock(9, 55, 5)), false),
        styled("A1", "合成十點稿1000", 120, None),
    ]);
    d.insert("1100".to_string(), vec![
        row("", "片頭", 60, Some(clock(10, 55, 0)), false),
        styled("A1", "合成十一點稿1100", 120, None),
        // 結尾是交接列，沒有 CM。
        row("====", "不雙框交接12", 30, Some(clock(11, 40, 0)), false),
        styled("C1", "合成預備稿1100", 60, None),
    ]);
    d.insert("1200".to_string(), vec![
        row("", "片頭", 60, Some(clock(11, 40, 0)), false),
        styled("A1", "合成午間稿1200", 600, None),
        row("=========", "=CM 1==", 180, None, false),
        row("", "====13:00====", 0, Some(clock(13, 0, 0)), false),
        styled("B1", "合成一點稿1200", 600, None),
        row("=========", "=CM 2==", 180, None, false),
        styled("C1", "合成一點半稿1200", 300, Some(clock(13, 30, 0))),
        styled("D1", "合成預備稿1200", 60, Some(clock(13, 56, 0))),
    ]);
    let mut thirteen: Vec<RundownRow> = (0..45).map(|i| row("", &format!("1300空列{i}"), 10, None, false)).collect();
    thirteen[0].hard = Some(clock(12, 55, 0));
    d.insert("1300".to_string(), thirteen);
    d.insert("1400".to_string(), vec![
        styled("Z9", "殘留舊稿", 60, Some(clock(6, 41, 0))),
        row("", "片頭", 60, Some(clock(13, 55, 0)), false),
        styled("A1", "合成兩點稿1400", 120, None),
    ]);
    d
}

fn spans() -> std::collections::BTreeMap<String, String> {
    crate::config::InewsConfig::default().slot_spans
}

fn plan_at(d: &HashMap<String, Vec<RundownRow>>, now: u32, spans: &std::collections::BTreeMap<String, String>) -> Plan {
    let names: Vec<String> = d.keys().cloned().collect();
    let mut probe = |name: &str| ShowProbe::of(d.get(name).map_or(&[][..], |r| r.as_slice()));
    plan_slots(&names, now, spans, 5, true, &mut probe).unwrap()
}

/// 同 `plan_at`，探測用 `ShowProbe::of_show`（帶停播節目設定），跟 App 一樣。
fn plan_slots_with(d: &HashMap<String, Vec<RundownRow>>, now: u32, spans: &std::collections::BTreeMap<String, String>, programs: &[&str]) -> Plan {
    let names: Vec<String> = d.keys().cloned().collect();
    let mut probe = |name: &str| ShowProbe::of_show(d.get(name).map_or(&[][..], |r| r.as_slice()), programs.iter().copied());
    plan_slots(&names, now, spans, 5, true, &mut probe).unwrap()
}

#[test]
fn earlier_windows_walk_back_over_valid_shows_only() {
    let d = day();
    let names: Vec<String> = d.keys().cloned().collect();
    let mut probe = |name: &str| ShowProbe::of(d.get(name).map_or(&[][..], |r| r.as_slice()));
    // 14:10：目前 1400，往前是 1200（1300 併入 1200）、1100、1000、0900、0800。
    let w = earlier_windows(&names, clock(14, 10, 0), &spans(), 5, true, &mut probe, 10);
    let shows: Vec<&str> = w.iter().map(|w| w.slot.show.as_str()).collect();
    assert_eq!(&shows[..5], ["1200", "1100", "1000", "0900", "0800"]);
    assert!(!shows.contains(&"1300") && !shows.contains(&"1400"));
    assert_eq!(w[0].end(), clock(13, 55, 0) as i64, "1200 runs to 1400's start");
    let w = earlier_windows(&names, clock(14, 10, 0), &spans(), 5, true, &mut probe, 2);
    assert_eq!(w.len(), 2);
}

fn titles(rows: &[RundownRow], sel: &Selection) -> Vec<String> {
    sel.rows.iter().map(|&i| rows[i].title.clone()).collect()
}

#[test]
fn the_0900_slot_runs_from_its_first_hard_time_to_the_next_slot() {
    let d = day();
    // 08:56 → 0900（0900 的第一個硬時間 08:55:00 已經到了）。
    let p = plan_at(&d, clock(8, 56, 0), &spans());
    assert_eq!(p.current.slot.show, "0900");
    assert!(p.switched_early);
    assert_eq!(p.current.start(), clock(8, 55, 0) as i64);
    assert_eq!(p.current.slot.source, StartSource::HardTime);
    assert_eq!(p.current.end(), clock(9, 55, 5) as i64);
    assert_eq!(p.previous.as_ref().unwrap().slot.show, "0800");
    // 08:54 還在 0800。
    let p = plan_at(&d, clock(8, 54, 0), &spans());
    assert_eq!(p.current.slot.show, "0800");
    assert!(!p.switched_early);
}

#[test]
fn the_time_cutoff_leaves_out_standby_stories_without_any_marker() {
    let d = day();
    let rows = &d["0900"];
    let p = plan_at(&d, clock(9, 30, 0), &spans());
    // 補掃（不看現在時間）：颱風陽台掉1800 算出 09:55:05 = 下一節開始，不納入。
    let sel = select_rows(rows, None, &p.current, false, None);
    assert_eq!(
        titles(rows, &sel),
        ["大片頭", "合成九點稿0900", "*CP1 下節預告一", "=COMMERCIAL 1==", "合成第二則0900", "下節預告三 2則", "=CM 3=="]
    );
    assert_eq!(sel.fates[8], Some(RowFate::AfterEnd));
    assert_eq!(rows[sel.first_excluded().unwrap()].title, "颱風陽台掉1800");
    assert_eq!(sel.rule, CutoffRule::None, "marker cutoff is off by default");
    // 09:00：第二則（09:01:50）還沒播。
    let sel = select_rows(rows, Some(clock(9, 0, 0)), &p.current, false, None);
    assert_eq!(titles(rows, &sel), ["大片頭", "合成九點稿0900", "*CP1 下節預告一", "=COMMERCIAL 1=="]);
    assert_eq!(sel.pending, 3);
}

#[test]
fn a_handoff_row_ends_the_1100_slot_without_a_commercial() {
    let d = day();
    let p = plan_at(&d, clock(11, 20, 0), &spans());
    assert_eq!(p.current.slot.show, "1100");
    assert_eq!(p.current.end(), clock(11, 40, 0) as i64);
    let rows = &d["1100"];
    let sel = select_rows(rows, None, &p.current, false, None);
    assert_eq!(titles(rows, &sel), ["片頭", "合成十一點稿1100"]);
}

#[test]
fn the_1200_rundown_runs_until_1400_starts_and_1300_is_skipped() {
    let d = day();
    for now in [clock(12, 0, 0), clock(13, 10, 0), clock(13, 54, 59)] {
        let p = plan_at(&d, now, &spans());
        assert_eq!(p.current.slot.show, "1200", "at {}", format_clock(now as i64));
        let next = p.current.next.as_ref().unwrap();
        assert_eq!(next.show, "1400");
        // 1400 的第一個硬時間 06:41 不在 13:30～14:15 之間 → 14:00 − 5 分鐘。
        assert_eq!(next.source, StartSource::Fallback);
        assert_eq!(p.current.end(), clock(13, 55, 0) as i64);
        assert!(p.skipped.contains(&("1300".to_string(), SkipReason::Spanned("1200".into()))));
        // 抓新判斷用的範圍（v0.3.31）：合併進來的 1300 在 13:00 再切開。
        let names: Vec<String> = d.keys().cloned().collect();
        let r = p.current.show_range(&names);
        assert_eq!((r.start, r.end, r.splits.clone()), (p.current.start(), clock(13, 55, 0) as i64, vec![clock(13, 0, 0) as i64]));
    }
    // 13:40：中間的 CM 和 ====13:00==== 都不會切斷，13:56 的預備稿不納入。
    let p = plan_at(&d, clock(13, 40, 0), &spans());
    let rows = &d["1200"];
    let sel = select_rows(rows, Some(clock(13, 40, 0)), &p.current, false, None);
    assert!(titles(rows, &sel).contains(&"合成一點半稿1200".to_string()));
    assert!(!titles(rows, &sel).contains(&"合成預備稿1200".to_string()));
    // 標記式截止打開的話會切在第一個 CM（舊行為，預設關閉）。
    let sel = select_rows(rows, Some(clock(13, 40, 0)), &p.current, false, Some(("預告", "=")));
    assert_eq!(sel.rule, CutoffRule::LastPrefixed);
    // 13:55 一到就換 1400。
    let p = plan_at(&d, clock(13, 55, 0), &spans());
    assert_eq!(p.current.slot.show, "1400");
    assert_eq!(p.previous.as_ref().unwrap().slot.show, "1200");
}

#[test]
fn a_show_with_no_styled_stories_is_skipped_even_without_a_span() {
    let d = day();
    let names: Vec<String> = d.keys().cloned().collect();
    let mut probe = |name: &str| ShowProbe::of(d.get(name).map_or(&[][..], |r| r.as_slice()));
    let p = plan_slots(&names, clock(13, 10, 0), &Default::default(), 5, false, &mut probe).unwrap();
    assert_eq!(p.current.slot.show, "1200");
    assert!(p.skipped.contains(&("1300".to_string(), SkipReason::Empty)));
    assert_eq!(p.current.next.as_ref().unwrap().show, "1400");
}

#[test]
fn without_a_span_an_empty_show_is_off_air_from_its_own_hard_time() {
    // 沒設 1200=1400 時，空的 1300 是停播節次：1200 在 1300 的硬時間 12:55 結束。
    let d = day();
    let p = plan_at(&d, clock(12, 30, 0), &Default::default());
    assert_eq!(p.current.slot.show, "1200");
    let next = p.current.next.as_ref().unwrap();
    assert_eq!((next.show.as_str(), next.off_air, next.source), ("1300", true, StartSource::HardTime));
    assert_eq!(p.current.end(), clock(12, 55, 0) as i64);
}

#[test]
fn a_first_hard_time_far_from_the_hour_falls_back_to_the_lead() {
    let two = clock(14, 0, 0);
    assert_eq!(slot_start(two, Some(clock(6, 41, 0)), 5), (clock(13, 55, 0) as i64, StartSource::Fallback));
    assert_eq!(slot_start(two, Some(clock(13, 30, 0)), 5), (clock(13, 30, 0) as i64, StartSource::HardTime));
    assert_eq!(slot_start(two, Some(clock(13, 29, 59)), 5).1, StartSource::Fallback);
    assert_eq!(slot_start(two, Some(clock(14, 15, 0)), 5).1, StartSource::HardTime);
    assert_eq!(slot_start(two, Some(clock(14, 15, 1)), 5).1, StartSource::Fallback);
    assert_eq!(slot_start(two, None, 5), (clock(13, 55, 0) as i64, StartSource::Fallback));
    // 午夜那節：23:55 = 整點前 5 分鐘。
    assert_eq!(slot_start(0, Some(clock(23, 55, 0)), 5), (-300, StartSource::HardTime));
}

#[test]
fn leftover_stories_far_before_the_slot_start_are_residual() {
    let d = day();
    let p = plan_at(&d, clock(14, 20, 0), &spans());
    assert_eq!(p.current.slot.show, "1400");
    let rows = &d["1400"];
    let sel = select_rows(rows, Some(clock(14, 20, 0)), &p.current, false, None);
    assert_eq!(sel.fates[0], Some(RowFate::Residual));
    assert_eq!(titles(rows, &sel), ["片頭", "合成兩點稿1400"]);
}

#[test]
fn the_midnight_show_takes_over_across_zero_hour() {
    let mut d = HashMap::new();
    d.insert("2300".to_string(), vec![styled("", "片頭", 600, Some(clock(22, 55, 0))), styled("A1", "十一點稿", 60, None)]);
    d.insert("2400".to_string(), vec![styled("", "片頭", 600, Some(clock(23, 55, 0))), styled("A1", "午夜稿", 60, None)]);
    assert_eq!(plan_at(&d, clock(0, 30, 0), &Default::default()).current.slot.show, "2400");
    assert_eq!(plan_at(&d, clock(23, 50, 0), &Default::default()).current.slot.show, "2300");
    let p = plan_at(&d, clock(23, 56, 0), &Default::default());
    assert_eq!(p.current.slot.show, "2400");
    assert!(p.switched_early);
    // 00:06：片頭（23:55）和午夜稿（00:05:00）都播過了。
    let p = plan_at(&d, clock(0, 6, 0), &Default::default());
    let sel = select_rows(&d["2400"], Some(clock(0, 6, 0)), &p.current, false, None);
    assert_eq!(sel.rows, vec![0, 1]);
}

#[test]
fn floats_are_left_out_unless_asked_for() {
    let d = day();
    let p = plan_at(&d, clock(9, 30, 0), &spans());
    let mut rows = d["0900"].clone();
    rows[1].floated = true;
    let sel = select_rows(&rows, None, &p.current, false, None);
    assert!(!sel.rows.contains(&1));
    assert_eq!(sel.fates[1], None);
    let sel = select_rows(&rows, None, &p.current, true, None);
    assert!(sel.rows.contains(&1));
}

#[test]
fn no_hard_time_means_nothing_is_aired() {
    let d = day();
    let p = plan_at(&d, clock(9, 30, 0), &spans());
    let rows = vec![styled("1", "a", 60, None), styled("2", "b", 60, None)];
    assert_eq!(compute_cume(&rows), vec![None, None]);
    let sel = select_rows(&rows, Some(clock(12, 0, 0)), &p.current, false, None);
    assert!(sel.rows.is_empty());
    assert_eq!(sel.fates[0], Some(RowFate::NoTime));
}

#[test]
fn the_delayed_sweep_waits_ten_minutes_after_the_switch_and_skips_a_continuing_span() {
    let d = day();
    let at = |h, m, swept: Option<&str>| {
        let p = plan_at(&d, clock(h, m, 0), &spans());
        sweep_target(&p, clock(h, m, 0), 10, swept).map(|w| (w.slot.show.clone(), w.end()))
    };
    // 0900 在 08:55 換節：09:04 還沒到；09:05 補掃 0800（結束在 08:55:00）。
    assert_eq!(at(9, 4, Some("0800")), None);
    assert_eq!(at(9, 5, Some("0800")), Some(("0800".into(), clock(8, 55, 0) as i64)));
    // 同一節補掃過就不再補。
    assert_eq!(at(9, 30, Some("0900")), None);
    // 1200 在 11:40 換節：11:49 還沒到，11:50 補掃 1100；13:10 目前還是 1200，不補。
    assert_eq!(at(11, 49, Some("1100")), None);
    assert_eq!(at(11, 50, Some("1100")), Some(("1100".into(), clock(11, 40, 0) as i64)));
    assert_eq!(at(13, 10, Some("1200")), None);
    // 1400 在 13:55 換節，14:05 補掃 1200，範圍到 13:55。
    assert_eq!(at(14, 4, Some("1200")), None);
    assert_eq!(at(14, 5, Some("1200")), Some(("1200".into(), clock(13, 55, 0) as i64)));
}

/// 平日晚上：2000 跨到 2200，2100 被合併；2200、2300 是關鍵時刻（只有 slug、沒有
/// 樣式）；2400 第一個硬時間 23:59:30；0100 收播、0200 以後到 0600 都是空的。
fn weekday_night() -> HashMap<String, Vec<RundownRow>> {
    let mut d = HashMap::new();
    d.insert("0600".to_string(), vec![
        row("", "片頭", 60, Some(clock(5, 55, 0)), false),
        styled("A1", "合成晨間稿0600", 120, None),
    ]);
    d.insert("1800".to_string(), vec![
        row("", "片頭", 60, Some(clock(17, 43, 0)), false),
        styled("A1", "合成晚間稿1800", 600, None),
        styled("B1", "合成七點稿1800", 600, Some(clock(19, 0, 0))),
    ]);
    d.insert("1900".to_string(), vec![row("", "1900空列", 10, None, false)]);
    d.insert("2000".to_string(), vec![
        row("", "片頭", 60, Some(clock(19, 55, 0)), false),
        styled("A1", "合成八點稿2000", 600, None),
        styled("B1", "合成九點稿2000", 600, Some(clock(21, 0, 0))),
        styled("C1", "合成九點半稿2000", 120, Some(clock(21, 50, 0))),
    ]);
    d.insert("2100".to_string(), vec![row("", "2100空列", 10, None, false)]);
    d.insert("2200".to_string(), vec![
        row("", "關鍵KS美中AI技術戰", 600, None, false),
        row("", "關鍵KS台海局勢", 600, None, false),
    ]);
    d.insert("2300".to_string(), vec![row("", "關鍵KS下半場", 600, None, false)]);
    d.insert("2400".to_string(), vec![
        row("", "片頭", 60, Some(clock(23, 59, 30)), false),
        styled("A1", "合成午夜稿2400", 120, None),
    ]);
    for show in ["0100", "0200", "0300", "0400", "0500"] {
        d.insert(show.to_string(), vec![]);
    }
    d
}

fn night_spans() -> std::collections::BTreeMap<String, String> {
    let mut s = spans();
    s.insert("2000".into(), "2200".into());
    s
}

#[test]
fn an_empty_slot_after_a_news_slot_is_off_air_and_ends_it_on_the_hour() {
    let d = weekday_night();
    // 21:30：目前 2000，範圍到 2200 的整點（關鍵時刻沒有硬時間，不提前 5 分）。
    let p = plan_at(&d, clock(21, 30, 0), &night_spans());
    assert_eq!(p.current.slot.show, "2000");
    assert_eq!(p.current.end(), clock(22, 0, 0) as i64);
    let next = p.current.next.as_ref().unwrap();
    assert_eq!((next.show.as_str(), next.off_air, next.source), ("2200", true, StartSource::Nominal));

    // 22:05：換到停播的 2200；22:09 還不補掃，22:10 補掃 2000。
    let p = plan_at(&d, clock(22, 5, 0), &night_spans());
    assert!(p.current.slot.off_air);
    assert_eq!(p.current.slot.show, "2200");
    assert!(sweep_target(&p, clock(22, 9, 0), 10, Some("2000")).is_none());
    let w = sweep_target(&p, clock(22, 10, 0), 10, Some("2000")).unwrap();
    assert_eq!((w.slot.show.as_str(), w.end()), ("2000", clock(22, 0, 0) as i64));

    // 23:30：2300 併入 2200（連續空節次），下一節是 2400。
    let p = plan_at(&d, clock(23, 30, 0), &night_spans());
    assert_eq!(p.current.slot.show, "2200");
    assert!(p.skipped.contains(&("2300".to_string(), SkipReason::OffAir("2200".into()))));
    assert_eq!(p.current.next.as_ref().unwrap().show, "2400");

    // 00:10：目前 2400，上一節是停播的 2200，不補掃。
    let p = plan_at(&d, clock(0, 10, 0), &night_spans());
    assert_eq!(p.current.slot.show, "2400");
    assert_eq!(p.previous.as_ref().unwrap().slot.show, "2200");
    assert!(sweep_target(&p, clock(0, 10, 0), 10, Some("2200")).is_none());
    // 2400 播到 0100 整點收播，01:10 補掃 2400。
    assert_eq!(p.current.end(), clock(1, 0, 0) as i64);
    let p = plan_at(&d, clock(1, 10, 0), &night_spans());
    assert_eq!(p.current.slot.show, "0100");
    let w = sweep_target(&p, clock(1, 10, 0), 10, Some("2400")).unwrap();
    assert_eq!(w.slot.show, "2400");
    // 0200～0500 併入 0100，下一節 0600。
    let p = plan_at(&d, clock(3, 0, 0), &night_spans());
    assert_eq!(p.current.slot.show, "0100");
    assert_eq!(p.current.next.as_ref().unwrap().show, "0600");
}

#[test]
fn backup_stories_under_ending_are_never_aired() {
    // 12/10：2200 停播，2000 的範圍到 22:00 整點；ENDING（21:50）下面的備用稿不算播出。
    let mut d = weekday_night();
    d.get_mut("2000").unwrap().extend([
        row("", "ENDING 50:00", 0, Some(clock(21, 52, 0)), false),
        row("", "節後廣告交關鍵", 0, None, false),
        styled("X1", "合成備用稿2100", 90, None),
        styled("X2", "合成備用稿1800", 80, None),
    ]);
    let now = clock(21, 58, 0);
    let p = plan_at(&d, now, &night_spans());
    assert_eq!(p.current.slot.show, "2000");
    assert_eq!(p.current.end(), clock(22, 0, 0) as i64, "停播的 2200 讓 2000 播到整點");
    let rows = &d["2000"];
    for sel in [select_rows(rows, Some(now), &p.current, false, None), select_rows(rows, None, &p.current, false, None)] {
        let got = titles(rows, &sel);
        assert!(got.contains(&"合成九點半稿2000".to_string()));
        assert!(got.contains(&"ENDING 50:00".to_string()), "ENDING 本身照常（不是稿件，不會寫）");
        assert!(!got.iter().any(|t| t.starts_with("合成備用稿")), "ENDING 以下不算播出：{got:?}");
        assert_eq!(sel.fates[rows.len() - 1], Some(RowFate::AfterEnd));
    }
    // 小寫、斜線寫法也算；float 的 ENDING、或稿件列／含英文子字串（Trending、Pending）不算。
    assert!(is_ending_row(&row("", "ending/5000", 0, None, false)));
    assert!(!is_ending_row(&row("", "ENDING", 0, None, true)));
    assert!(!is_ending_row(&row("", "08:54end廣告一分", 60, None, false)));
    assert!(!is_ending_row(&styled("A1", "Trending熱潮1800", 90, None)));
    assert!(!is_ending_row(&row("", "Pending話題1800", 0, None, false)));
    assert!(!is_ending_row(&styled("A2", "ENDING 特別企劃1800", 90, None)));
}

#[test]
fn a_program_rundown_with_a_leftover_story_is_still_off_air() {
    // 12/01、12/02 的 2200：關鍵時刻 rundown 沒有硬時間，留著一則從新聞 rundown 搬來的稿。
    let program = vec![
        row("", "當天錄影來賓名單", 0, None, false),
        row("", "關鍵KS合成片段", 0, None, false),
        styled("", "合成殘留稿1100", 0, None),
    ];
    assert!(ShowProbe::of(&program).has_stories, "舊判斷：有殘留稿就當一般節次");
    let probe = ShowProbe::of_show(&program, ["關鍵KS"]);
    assert!(!probe.has_stories, "對得到節目、沒有硬時間：停播");
    // 沒設節目、或設定空白：照舊。
    assert!(ShowProbe::of_show(&program, []).has_stories);
    assert!(ShowProbe::of_show(&program, [" "]).has_stories);
    // 新聞節：有硬時間，就算有一列 關鍵KS 開頭（宣傳）也照常是有稿的節次。
    let mut news = program.clone();
    news[0].hard = Some(clock(21, 55, 0));
    assert!(ShowProbe::of_show(&news, ["關鍵KS"]).has_stories);
    // 新聞節還沒打硬時間、但沒有節目列：照常有稿。
    let plain = vec![styled("A1", "合成新聞2200", 60, None)];
    assert!(ShowProbe::of_show(&plain, ["關鍵KS"]).has_stories);
    // 換到規劃節次：用新判斷，2200 是停播節次。
    let mut d = weekday_night();
    d.insert("2200".to_string(), program);
    let p = plan_slots_with(&d, clock(22, 5, 0), &night_spans(), &["關鍵KS"]);
    assert_eq!(p.current.slot.show, "2200");
    assert!(p.current.slot.off_air);
}

#[test]
fn a_typhoon_overrun_into_0100_is_a_normal_slot() {
    let mut d = weekday_night();
    d.insert("0100".to_string(), vec![
        row("", "片頭", 60, Some(clock(0, 58, 0)), false),
        styled("A1", "合成颱風稿0100", 120, None),
    ]);
    let p = plan_at(&d, clock(1, 5, 0), &night_spans());
    assert_eq!(p.current.slot.show, "0100");
    assert!(!p.current.slot.off_air);
    assert_eq!(p.current.next.as_ref().unwrap().show, "0200");
    assert!(p.current.next.as_ref().unwrap().off_air);
}

#[test]
fn with_off_air_turned_off_empty_slots_are_skipped_as_before() {
    let d = weekday_night();
    let names: Vec<String> = d.keys().cloned().collect();
    let mut probe = |name: &str| ShowProbe::of(d.get(name).map_or(&[][..], |r| r.as_slice()));
    let p = plan_slots(&names, clock(22, 30, 0), &night_spans(), 5, false, &mut probe).unwrap();
    assert_eq!(p.current.slot.show, "2000");
    assert_eq!(p.current.next.as_ref().unwrap().show, "2400");
}

#[test]
fn cume_follows_hard_times_and_skips_floats() {
    // 對照真實 0900 rundown：=CM 3==（＠35400 = 09:50:00，總長 5:05）之後的兩則。
    let rows = vec![
        row("", "前面的稿", 100, None, false),
        row("=========", "=CM 3==", 305, Some(35400), false),
        row("", "版型框", 999, None, true),
        row("A1", "颱風陽台掉1800", 127, None, false),
        row("A2", "合成屋頂受損1800", 60, None, false),
    ];
    let cume = compute_cume(&rows);
    let clock: Vec<String> = cume.iter().map(|c| format_clock(c.unwrap())).collect();
    assert_eq!(clock, ["09:50:00", "09:50:00", "09:55:05", "09:55:05", "09:57:12"]);
}

#[test]
fn the_cutoff_markers_still_work_when_turned_on() {
    assert_eq!(find_cutoff(&day()["0900"], "預告", "="), (Some(6), CutoffRule::AfterPreview));
    assert_eq!(find_cutoff(&day()["0900"], "預告", "#"), (None, CutoffRule::None));
}

#[test]
fn file_names_are_unique_and_safe() {
    let t = names(&["颱風/陽台", "颱風/陽台", "", "a:b"]);
    assert_eq!(unique_file_names(&t), ["颱風_陽台.txt", "颱風_陽台_2.txt", "未命名.txt", "a_b.txt"]);
}

#[test]
fn dividers_use_the_show_hour() {
    assert_eq!(format_divider("==== {hh} ====", "0800"), "==== 08 ====");
    assert_eq!(format_divider("====== {show}", "2400"), "====== 2400");
}

#[test]
fn an_anchor_without_an_ae_still_expands_to_an_empty_block() {
    let nsml = "<nsml><fields></fields><body><p><a idref=\"9\"/></p><p>內文</p></body></nsml>";
    assert_eq!(parse_nsml(nsml).body_lines, ["[<", ">]", "", "內文"]);
}

#[test]
fn pi_and_other_p_prefixed_tags_are_not_paragraphs() {
    let nsml = "<body><p>前<pi>（主播）</pi>後</p><p></p></body>";
    assert_eq!(parse_nsml(nsml).body_lines, ["前（主播）後", ""]);
}

fn live(page: &str, title: &str, style: &str, hard: Option<u32>) -> RundownRow {
    RundownRow { style: style.into(), ..styled(page, title, 0, hard) }
}

/// 1600 節：直進 0:00 在 15:59，後面三則依 0:00 推算為 15:59、16:00、16:02。
fn live_show(new_hard: Option<u32>) -> HashMap<String, Vec<RundownRow>> {
    let mut d = HashMap::new();
    d.insert("1600".to_string(), vec![
        styled("", "片頭", 60, Some(clock(15, 55, 0))),
        styled("A1", "合成前稿1600", 180, None),
        live("A2", "合成直進稿", "直進", None),
        styled("A3", "合成落物砸車1600", 60, new_hard),
        styled("A4", "合成單車事故1200", 120, None),
        styled("A5", "合成後稿1600", 60, None),
    ]);
    d.insert("1500".to_string(), vec![styled("", "片頭", 60, Some(clock(14, 55, 0)))]);
    d.insert("1700".to_string(), vec![styled("", "片頭", 60, Some(clock(16, 55, 0)))]);
    d
}

fn held_selection(d: &HashMap<String, Vec<RundownRow>>, now: u32) -> (Selection, Vec<OpenLiveHold>) {
    let p = plan_at(d, now, &Default::default());
    assert_eq!(p.current.slot.show, "1600");
    let rows = &d["1600"];
    let mut sel = select_rows(rows, Some(now), &p.current, false, None);
    let holds = hold_after_open_live(rows, &mut sel, now, &p.current, 30);
    (sel, holds)
}

/// 1400 節換節前的預告區（照 12/02 的 rundown 和 11/22 合成預告露臉1430 合成）：
/// @@預告 → 預告列 → 露臉的稿 0:00 → 空白列 → CM。
fn preview_show() -> HashMap<String, Vec<RundownRow>> {
    let mut d = HashMap::new();
    d.insert("1400".to_string(), vec![
        row("", "片頭", 60, Some(clock(13, 55, 0)), false),
        styled("A1", "合成前稿1400", 120, None),
        row("", "@@預告", 0, None, false),
        styled("*CP3", "預告(慎選有吸引力的)", 0, None),
        styled("#339", "合成露臉稿1430", 0, None),
        live("#340", "合成露臉直進1500", "SL", Some(clock(13, 58, 0))),
        row("", "", 0, None, false),
        styled("=====", "=====CM4=====", 150, None),
        styled("A2", "合成後稿1400", 60, None),
        row("", "(不預告)", 0, None, false),
        styled("A3", "合成不預告0:00稿", 0, None),
        row("", "下節預告三", 0, None, false),
        styled("A4", "合成最後露臉1500", 0, None),
        row("", "14:55午安片頭", 0, Some(clock(14, 2, 0)), false),
        styled("A5", "合成片頭後0:00稿", 0, None),
    ]);
    d.insert("1300".to_string(), vec![styled("", "片頭", 60, Some(clock(12, 55, 0)))]);
    d.insert("1500".to_string(), vec![styled("", "片頭", 60, Some(clock(14, 55, 0)))]);
    d
}

#[test]
fn stories_under_a_preview_wait_until_they_really_air() {
    let d = preview_show();
    let now = clock(14, 10, 0);
    let p = plan_at(&d, now, &Default::default());
    assert_eq!(p.current.slot.show, "1400");
    let rows = &d["1400"];
    let mut sel = select_rows(rows, Some(now), &p.current, false, None);
    assert!(titles(rows, &sel).contains(&"合成露臉稿1430".to_string()), "沒擋的話預告區的稿會被當成已播出");
    let held = hold_preview_teasers(rows, &mut sel, "預告", "=");
    // 預告底下到 CM 之間 0:00 的稿（有硬時間、有樣式的也算）、下節預告三底下到片頭之間的稿。
    assert_eq!(held, [4, 5, 12]);
    assert_eq!(sel.fates[4], Some(RowFate::PreviewTeaser));
    let got = titles(rows, &sel);
    for t in ["合成露臉稿1430", "合成露臉直進1500", "合成最後露臉1500"] {
        assert!(!got.contains(&t.to_string()), "{t} 不該寫");
    }
    // 預告列本身、CM 後的稿、「不預告」底下的稿、有硬時間的片頭之後的稿照常。
    for t in ["預告(慎選有吸引力的)", "合成後稿1400", "合成不預告0:00稿", "合成片頭後0:00稿"] {
        assert!(got.contains(&t.to_string()), "{t} 應該照常納入");
    }
    assert_eq!(sel.excluded, sel.fates.iter().filter(|f| matches!(f, Some(f) if *f != RowFate::Aired)).count());
    // 延遲補掃（不看現在時間）一樣擋；關鍵字或序號開頭留空白＝不擋。
    let mut sweep = select_rows(rows, None, &p.current, false, None);
    assert_eq!(hold_preview_teasers(rows, &mut sweep, "預告", "="), [4, 5, 12]);
    let mut off = select_rows(rows, Some(now), &p.current, false, None);
    assert!(hold_preview_teasers(rows, &mut off, "", "=").is_empty());
    assert!(hold_preview_teasers(rows, &mut off, "預告", " ").is_empty());
}

#[test]
fn blank_style_timecode_teaser_under_preview_is_held_until_real_story_airs() {
    // 重現 12/19 1400：預告底下放了空白樣式、長度 0:00、slug 帶時間標的露臉稿，真正 SOT 排在後面。
    let mut d = HashMap::new();
    d.insert("1400".to_string(), vec![
        row("", "片頭", 60, Some(clock(13, 55, 0)), false),
        styled("A1", "合成前稿1400", 60, None),
        styled("*CP1", "預告(慎選有吸引力的)", 15, None),
        row("", "合成空白樣式露臉1200", 0, None, false),
        row("0910", "話題人物", 0, None, false),
        styled("*17", "合成後稿1100", 120, None),
        styled("*15", "合成空白樣式露臉1200", 113, None),
        // 預告底下若緊接「空白樣式但有長度」的真稿，不應被暫緩且要結束預告區。
        styled("*CP2", "預告(第二段)", 15, None),
        row("", "合成空白有長真稿1400", 60, None, false),
        styled("A2", "合成真稿後零秒稿1400", 0, None),
    ]);
    d.insert("1300".to_string(), vec![styled("", "片頭", 60, Some(clock(12, 55, 0)))]);
    d.insert("1500".to_string(), vec![styled("", "片頭", 60, Some(clock(14, 55, 0)))]);

    let now = clock(14, 30, 0);
    let p = plan_at(&d, now, &Default::default());
    let rows = &d["1400"];
    let mut sel = select_rows(rows, Some(now), &p.current, false, None);
    let held = hold_preview_teasers(rows, &mut sel, "預告", "=");
    assert_eq!(held, [3], "只暫緩預告底下 0:00 的空白樣式時間標露臉稿，不誤攔結構列或有長度稿");
    assert_eq!(sel.fates[3], Some(RowFate::PreviewTeaser));
    assert_eq!(sel.fates[4], Some(RowFate::Aired));
    assert_eq!(sel.fates[6], Some(RowFate::Aired));
    assert_eq!(sel.fates[8], Some(RowFate::Aired));
    assert_eq!(sel.fates[9], Some(RowFate::Aired));

    // 補掃／時間校正（now = None）同樣只留真正播出的那一列，不會出現 rundown 2 列無法配對。
    let mut sweep = select_rows(rows, None, &p.current, false, None);
    assert_eq!(hold_preview_teasers(rows, &mut sweep, "預告", "="), [3]);
    let same_slug_count = sweep.rows.iter().filter(|&&i| rows[i].title == "合成空白樣式露臉1200").count();
    assert_eq!(same_slug_count, 1);
}

#[test]
fn rows_after_an_open_live_wait_for_a_new_hard_time() {
    let d = live_show(None);
    let (sel, holds) = held_selection(&d, clock(16, 5, 0));
    assert_eq!(titles(&d["1600"], &sel), ["片頭", "合成前稿1600", "合成直進稿"]);
    assert_eq!(sel.fates[3], Some(RowFate::HeldByOpenLive));
    assert_eq!(sel.fates[5], Some(RowFate::HeldByOpenLive));
    assert_eq!(sel.held, 3);
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].live, 2);
    assert_eq!(holds[0].held, vec![3, 4, 5]);
    assert!(!holds[0].expired);
}

#[test]
fn a_new_hard_time_after_the_live_restores_the_normal_rule() {
    // 16:10 製作人在下一則設了 16:11:00 硬時間；現在 16:13。
    let d = live_show(Some(clock(16, 11, 0)));
    let (sel, holds) = held_selection(&d, clock(16, 13, 0));
    assert!(holds.is_empty());
    assert_eq!(titles(&d["1600"], &sel), ["片頭", "合成前稿1600", "合成直進稿", "合成落物砸車1600", "合成單車事故1200"]);
    assert_eq!(sel.fates[5], Some(RowFate::Pending), "16:14:00 還沒播");
    // 硬時間設了但還沒到（16:10）：直進後面的列照樣是還沒播。
    let (sel, holds) = held_selection(&d, clock(16, 10, 0));
    assert!(holds.is_empty());
    assert_eq!(sel.fates[3], Some(RowFate::Pending));
}

#[test]
fn the_hold_gives_up_after_thirty_minutes_without_a_hard_time() {
    let d = live_show(None);
    // 直進 15:59:00 開始。
    let (sel, holds) = held_selection(&d, clock(16, 28, 59));
    assert_eq!(sel.held, 3);
    assert!(!holds[0].expired);
    let (sel, holds) = held_selection(&d, clock(16, 29, 0));
    assert_eq!(sel.held, 0);
    assert!(holds[0].expired);
    assert_eq!(sel.rows.len(), 6);
}

#[test]
fn a_live_with_a_length_or_a_non_live_style_does_not_hold() {
    let mut d = live_show(None);
    d.get_mut("1600").unwrap()[2].total = 300;
    assert!(held_selection(&d, clock(16, 5, 0)).1.is_empty());
    let mut d = live_show(None);
    d.get_mut("1600").unwrap()[2].style = "SOT".into();
    assert!(held_selection(&d, clock(16, 5, 0)).1.is_empty());
    // Spelling variants of the live styles count.
    let mut d = live_show(None);
    d.get_mut("1600").unwrap()[2].style = "d-live".into();
    assert_eq!(held_selection(&d, clock(16, 5, 0)).0.held, 3);
}

#[test]
fn a_live_that_has_not_started_holds_nothing() {
    let d = live_show(None);
    let (sel, holds) = held_selection(&d, clock(15, 58, 0));
    assert!(holds.is_empty());
    assert_eq!(sel.held, 0);
}

fn dated_story(page: &str, create: &str, modify: &str) -> NsmlStory {
    parse_nsml(&format!(
        "<nsml><fields>\
         <string id=\"page-number\">{page}</string>\
         <string id=\"title\">合成複查稿</string>\
         <string id=\"v-style\">sl</string>\
         <date id=\"create-date\">{create}</date>\
         <date id=\"modify-date\">{modify}</date>\
         </fields></nsml>"
    ))
}

#[test]
fn recheck_skips_story_created_after_show_end() {
    let show_end = 1_797_824_400; // 2026-12-21 11:40:00+08:00
    // 容許誤差內（+5 分鐘整）：不擋。
    let within_grace = dated_story("", &(show_end + RECHECK_POST_END_GRACE_SECS).to_string(), "");
    assert_eq!(recheck_skip_reason(&within_grace, show_end), None);
    // 超過容許誤差（+5 分 1 秒），即使有填序號仍擋下（物理上不可能在已結束節次播出）。
    let created_late = show_end + RECHECK_POST_END_GRACE_SECS + 1;
    let paged_late = dated_story("*274", &created_late.to_string(), &created_late.to_string());
    assert_eq!(
        recheck_skip_reason(&paged_late, show_end),
        Some(RecheckSkip::CreatedAfterEnd { create_unix: created_late })
    );
}

#[test]
fn recheck_skips_unpaged_story_modified_after_show_end_but_allows_paged_or_pre_end() {
    let show_end = 1_797_824_400;
    let pre = (show_end - 3600).to_string();
    let post = (show_end + RECHECK_POST_END_GRACE_SECS + 60).to_string();

    // 舊稿被借到已結束節次稿單改寫（無序號＋事後修改）：擋下。
    let unpaged_post = dated_story(" ", &pre, &post);
    assert_eq!(
        recheck_skip_reason(&unpaged_post, show_end),
        Some(RecheckSkip::UnpagedModifiedAfterEnd { modify_unix: show_end + RECHECK_POST_END_GRACE_SECS + 60 })
    );
    // 有序號的既有稿在節次後修改（如製作人補標記／修文）：放行。
    let paged_post = dated_story("*05", &pre, &post);
    assert_eq!(recheck_skip_reason(&paged_post, show_end), None);
    // 無序號但修改時間在節次結束前：放行。
    let unpaged_pre = dated_story("", &pre, &(show_end - 60).to_string());
    assert_eq!(recheck_skip_reason(&unpaged_pre, show_end), None);
    // 缺少時間欄位或非數字（如舊範本／最小假稿）：不誤擋。
    let missing_dates = dated_story("", "", "bad");
    assert_eq!(recheck_skip_reason(&missing_dates, show_end), None);
}
