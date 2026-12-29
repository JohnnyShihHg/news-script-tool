use super::*;
use crate::config::DividerPosition;

fn kw() -> Vec<String> {
    crate::config::MarkersConfig::default().refresh_keywords
}

fn hm(h: i64, m: i64) -> i64 {
    h * 3600 + m * 60
}

fn show_range(show: &str, nominal_h: u32, start: i64, end: i64, splits: Vec<i64>) -> ShowRange {
    ShowRange { show: show.into(), nominal: nominal_h * 3600, start, end, splits }
}

#[test]
fn earlier_show_in_doc_line_is_not_same_show_in_doc() {
    let doc = "\
==========1217==========
==== 12 ====
合成重播甲1200 SOT 11:48:15
合成重播甲標題
合成重播乙1200 短sot 13:31:16
合成重播乙標題
==== 15 ====
合成當節丙1500 SOT 15:48:44
合成當節丙標題
";
    let days = day_sections(doc, "1217", "1216");
    let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);

    // 1200 寫過、1500 重播：仍是 InDoc（文稿工具不重寫），但 same_show_in_doc 必須是 false，
    // 避免 [別台寫入] 把 1200 舊稿誤當成 1500 新寫入送去剪輯。
    let q_old1 = EntryQuery {
        slug: "合成重播甲1200",
        time: "15:38:33",
        title: "合成重播甲標題",
        show: "1500",
        range: Some(&r1500),
        divider_position: DividerPosition::Before,
    };
    let res1 = match_in_days(q_old1, &days, doc, &kw(), None);
    assert_eq!(res1.status, MatchStatus::InDoc);
    assert!(!res1.same_show_in_doc);

    let q_old2 = EntryQuery { slug: "合成重播乙1200", time: "15:19:55", ..q_old1 };
    let res2 = match_in_days(q_old2, &days, doc, &kw(), None);
    assert_eq!(res2.status, MatchStatus::InDoc);
    assert!(!res2.same_show_in_doc);

    // 本節次 1500 真正寫入的稿：InDoc 且 same_show_in_doc = true。
    let q_cur = EntryQuery {
        slug: "合成當節丙1500",
        time: "15:48:44",
        title: "合成當節丙標題",
        show: "1500",
        range: Some(&r1500),
        divider_position: DividerPosition::Before,
    };
    let res3 = match_in_days(q_cur, &days, doc, &kw(), None);
    assert_eq!(res3.status, MatchStatus::InDoc);
    assert!(res3.same_show_in_doc);
}

#[test]
fn regrab_written_in_current_show_matches_last_line_as_same_show() {
    let doc = "\
==========1217==========
==== 12 ====
(抓新)合成抓新1200 SOT 11:48:15
==== 15 ====
合成抓新1200 SOT 15:38:33
";
    let days = day_sections(doc, "1217", "1216");
    let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
    let q = EntryQuery {
        slug: "合成抓新1200",
        time: "15:38:33",
        title: "標題",
        show: "1500",
        range: Some(&r1500),
        divider_position: DividerPosition::Before,
    };
    let res = match_in_days(q, &days, doc, &kw(), None);
    assert_eq!(res.status, MatchStatus::InDoc);
    assert!(res.same_show_in_doc);
}

#[test]
fn future_timed_refresh_marker_not_yet_is_not_same_show_in_doc() {
    let doc = "\
==========1217==========
==== 15 ====
(抓18)合成晚點抓1200 SOT 12:10:00
(抓18)合成無時標1200
";
    let days = day_sections(doc, "1217", "1216");
    let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
    for slug in ["合成晚點抓1200", "合成無時標1200"] {
        let q = EntryQuery {
            slug,
            time: "15:20:00",
            title: "標題",
            show: "1500",
            range: Some(&r1500),
            divider_position: DividerPosition::Before,
        };
        let res = match_in_days(q, &days, doc, &kw(), None);
        assert_eq!(res.status, MatchStatus::InDoc);
        assert!(!res.same_show_in_doc, "{slug} 的 (抓18) 還沒到時間，不能算本節別台寫入");
    }
}

#[test]
fn merged_two_hour_show_separates_second_hour_rerun_but_allows_boundary_jitter() {
    let doc = "\
==========1217==========
==== 12 ====
合成併節重播1200 SOT 12:05:00
合成整點微調1200 SOT 12:58:00
";
    let days = day_sections(doc, "1217", "1216");
    let r1200 = show_range("1200", 12, hm(11, 40), hm(13, 55), vec![hm(13, 0)]);

    // 12:05 寫入、13:30 重播（跨段且相距 85 分鐘）→ 非同次寫入
    let q_rerun = EntryQuery {
        slug: "合成併節重播1200",
        time: "13:30:00",
        title: "標題",
        show: "1200",
        range: Some(&r1200),
        divider_position: DividerPosition::Before,
    };
    let r_rerun = match_in_days(q_rerun, &days, doc, &kw(), None);
    assert_eq!(r_rerun.status, MatchStatus::InDoc);
    assert!(!r_rerun.same_show_in_doc);

    // 12:58 寫入、13:01 微調（跨整點但僅差 3 分鐘）→ 仍屬同一次寫入
    let q_jitter = EntryQuery { slug: "合成整點微調1200", time: "13:01:00", ..q_rerun };
    let r_jitter = match_in_days(q_jitter, &days, doc, &kw(), None);
    assert_eq!(r_jitter.status, MatchStatus::InDoc);
    assert!(r_jitter.same_show_in_doc);
}

#[test]
fn cross_midnight_2400_and_untimed_lines_respect_show_boundaries() {
    let doc_before = "\
==========1217==========
==== 12 ====
合成手打舊節
==== 15 ====
合成手打本節
==== 24 ====
合成跨夜2400 SOT 23:58:00
";
    let days = day_sections(doc_before, "1217", "1216");
    let r1500 = show_range("1500", 15, hm(14, 55), hm(15, 55), vec![]);
    let r2400 = show_range("2400", 0, -hm(0, 5), hm(1, 0), vec![]);

    let q_old = EntryQuery {
        slug: "合成手打舊節",
        time: "15:10:00",
        title: "標題",
        show: "1500",
        range: Some(&r1500),
        divider_position: DividerPosition::Before,
    };
    assert!(!match_in_days(q_old, &days, doc_before, &kw(), None).same_show_in_doc);

    let q_cur = EntryQuery { slug: "合成手打本節", ..q_old };
    assert!(match_in_days(q_cur, &days, doc_before, &kw(), None).same_show_in_doc);

    let q_mid = EntryQuery {
        slug: "合成跨夜2400",
        time: "23:58:30",
        title: "標題",
        show: "2400",
        range: Some(&r2400),
        divider_position: DividerPosition::Before,
    };
    assert!(match_in_days(q_mid, &days, doc_before, &kw(), None).same_show_in_doc);

    // divider_position = After：12 節的分隔線在 12 節稿下方；14 節分隔線下方尚未收尾的是 15 節。
    let doc_after = "\
==========1217==========
合成手打舊節
==== 12 ====
==== 14 ====
合成手打本節
";
    let days_after = day_sections(doc_after, "1217", "1216");
    let q_after_old = EntryQuery { divider_position: DividerPosition::After, ..q_old };
    assert!(!match_in_days(q_after_old, &days_after, doc_after, &kw(), None).same_show_in_doc);
    let q_after_cur = EntryQuery { divider_position: DividerPosition::After, ..q_cur };
    assert!(match_in_days(q_after_cur, &days_after, doc_after, &kw(), None).same_show_in_doc);
}

#[test]
fn same_show_claim_prefix_marks_removed_but_same_show_in_doc_for_other_pc_write() {
    let doc = "\
==========1216==========
==== 17 ====
UP 合成隔日重播1700 SOT 17:05:00
合成隔日重播標題
==========1217==========
==== 12 ====
AB 合成舊節領稿1200 SOT 12:10:00
==== 17 ====
U 合成單字領稿1600 短SOT 17:07:42 政
UP 合成上傳領稿1700 SL 17:06:41
AB 合成雙碼領稿1700 SOT 17:08:00
00 合成數字領稿1700 SOT 17:09:00
(TEL) UP 合成電連領稿1700 TEL 17:10:00
(X) 合成叉叉不上1700 SOT 17:11:00
(勿上網) 合成勿網不上1700 SOT 17:12:00
(X/threads) 合成社群不上1700 SOT 17:13:00
勿上網 合成無括勿網1700 SOT 17:14:00
X 合成單叉不上1700 SOT 17:15:00
src- 合成來源不上1700 SOT 17:16:00
U (勿上網) 合成領稿加勿網1700 SOT 17:17:00
";
    let days = day_sections(doc, "1217", "1216");
    let r1700 = show_range("1700", 17, hm(16, 55), hm(17, 45), vec![]);
    let strip = vec!["最新》".to_string()];
    let query = |slug: &'static str, time: &'static str, title: &'static str| EntryQuery {
        slug,
        time,
        title,
        show: "1700",
        range: Some(&r1700),
        divider_position: DividerPosition::Before,
    };

    // 本節次純領稿代號：維持 Removed（不重寫、不進關鍵字），但 same_show_in_doc = true 供補記 [別台寫入]
    for (slug, time) in [
        ("合成單字領稿1600", "17:07:42"),
        ("合成上傳領稿1700", "17:06:41"),
        ("合成雙碼領稿1700", "17:08:00"),
        ("合成數字領稿1700", "17:09:00"),
        ("合成電連領稿1700", "17:10:00"),
    ] {
        let r = match_in_days(query(slug, time, "標題"), &days, doc, &kw(), Some(&strip));
        assert_eq!(r.status, MatchStatus::Removed, "{slug} 應維持 Removed");
        assert!(r.same_show_in_doc, "{slug} 為本節次領稿，應標 same_show_in_doc = true");
    }

    // 不上網／剔除／非純代號前綴：same_show_in_doc 必須是 false，絕不誤送剪輯
    for (slug, time) in [
        ("合成叉叉不上1700", "17:11:00"),
        ("合成勿網不上1700", "17:12:00"),
        ("合成社群不上1700", "17:13:00"),
        ("合成無括勿網1700", "17:14:00"),
        ("合成單叉不上1700", "17:15:00"),
        ("合成來源不上1700", "17:16:00"),
        ("合成領稿加勿網1700", "17:17:00"),
    ] {
        let r = match_in_days(query(slug, time, "標題"), &days, doc, &kw(), Some(&strip));
        assert_eq!(r.status, MatchStatus::Removed, "{slug} 應為 Removed");
        assert!(!r.same_show_in_doc, "{slug} 屬不上網／非領稿前綴，不能標 same_show_in_doc");
    }

    // 較早節次（1200）領稿重播：不得在 1700 誤觸 same_show_in_doc
    let r_old = match_in_days(query("合成舊節領稿1200", "17:20:00", "標題"), &days, doc, &kw(), Some(&strip));
    assert_eq!(r_old.status, MatchStatus::Removed);
    assert!(!r_old.same_show_in_doc);

    // 前一天已領稿跨天重播：cross_day = true 且 same_show_in_doc = false
    let r_prev = match_in_days(
        query("合成隔日重播1700", "17:25:00", "合成隔日重播標題"),
        &days,
        doc,
        &kw(),
        Some(&strip),
    );
    assert_eq!(r_prev.status, MatchStatus::Removed);
    assert!(r_prev.cross_day);
    assert!(!r_prev.same_show_in_doc);
}

#[test]
fn match_in_days_handles_large_document_fast_without_quadratic_divider_scan() {
    use std::fmt::Write;
    let mut doc = String::with_capacity(64 * 1024);
    doc.push_str("==========1227==========\n==== 07 ====\n");
    for i in 0..300 {
        writeln!(doc, "昨日稿{i:03} SOT 07:00:00 社會\n昨日標題第{i}則").unwrap();
    }
    doc.push_str("==========1228==========\n");
    for h in [7, 8, 9, 12, 14, 17, 18] {
        writeln!(doc, "==== {h:02} ====").unwrap();
        for i in 0..200 {
            writeln!(doc, "合成稿{h:02}_{i:03} SOT {h:02}:10:00 社會\n合成標題{h:02}_{i:03}").unwrap();
        }
    }
    let days = day_sections(&doc, "1228", "1227");
    let r1800 = show_range("1800", 18, hm(17, 45), hm(19, 55), vec![hm(19, 0)]);
    let strip = vec!["最新》".to_string()];

    let t0 = std::time::Instant::now();
    for i in 0..150 {
        let slug = format!("未寫新稿{i:03}");
        let q = EntryQuery {
            slug: &slug,
            time: "18:30:00",
            title: "全新合成標題",
            show: "1800",
            range: Some(&r1800),
            divider_position: DividerPosition::Before,
        };
        let res = match_in_days(q, &days, &doc, &kw(), Some(&strip));
        assert_eq!(res.status, MatchStatus::ToCut);
    }
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 1500,
        "150 則對 1500+ 行比對過慢：{elapsed:?}"
    );
}
