use super::*;

fn refresh() -> Vec<String> {
    vec!["抓新".to_string()]
}

// Synthetic rundown lines. Their *shapes* mirror what the live collaboration tool
// produces -- date/section dividers, bracketed and numeric prefixes, a refresh tag
// sitting directly before a slug and another buried further back, and fullwidth
// punctuation -- because those shapes are what the matching rules turn on. The
// wording is invented: real rundowns carry unpublished copy and are marked 勿上網.
const DOC_TEXT: &str = "\
========0807========
(勿上網)合成保固報導0600 短sot
(勿上網)合成警務報導0630 短sot
======0600
03 合成開幕報導0600 BS 06：08：32
YH 合成氣象 06：24：02
======1800
03 合成飲料報導1200 SOT 12:06:50 中部中心 06/17
(抓新) 合成物價報導1800 SOT 18:17:54 生活
抓新 20後(合成事務所YT) 合成司法報導1800 SOT 19:02:27 中部中心 獨
合成颱風報導1530 直進 15:30:37
";

#[test]
fn the_tools_own_tel_marker_is_not_a_prefix_but_other_marks_still_are() {
    let doc = "\
(TEL)合成電連甲1400 SL 14:02:56 社
（ＴＥＬ）合成電連乙1400 電連 14:10:00
(TEL)(抓新)合成電連丙1400 SL 14:20:00
(TEL)(勿上網)合成電連丁1400 TEL 14:30:00
";
    assert_eq!(match_slug("合成電連甲1400", doc, &refresh()).status, MatchStatus::InDoc);
    assert_eq!(match_slug("合成電連乙1400", doc, &refresh()).status, MatchStatus::InDoc);
    assert_eq!(match_entry("合成電連丙1400", "14:25:00", doc, &refresh()).status, MatchStatus::KeepRefresh);
    assert_eq!(match_entry("合成電連丙1400", "14:20:00", doc, &refresh()).status, MatchStatus::InDoc);
    assert_eq!(match_slug("合成電連丁1400", doc, &refresh()).status, MatchStatus::Removed);
    // 晚報照舊：(TEL) 也是括號標記，算沒上網（使用者決定不改）。
    assert_eq!(match_evening("合成電連甲1400", doc, &[]).status, EveningStatus::NoOnline);
}

#[test]
fn slug_with_no_prefix_is_already_in_the_doc() {
    let r = match_slug("合成颱風報導1530", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::InDoc);
    assert!(r.matched_line.is_some());
}

#[test]
fn slug_missing_from_doc_entirely_is_to_cut() {
    let r = match_slug("完全沒出現的新聞0000", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::ToCut);
    assert_eq!(r.matched_line, None);
}

#[test]
fn slug_with_non_refresh_prefix_is_removed() {
    let r = match_slug("合成保固報導0600", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn slug_with_numeric_prefix_is_removed() {
    let r = match_slug("合成飲料報導1200", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn slug_with_refresh_keyword_directly_before_is_kept() {
    let r = match_slug("合成物價報導1800", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
}

#[test]
fn an_hour_in_brackets_before_the_slug_counts_as_a_regrab() {
    // (19)slug1800 = 抓 19 那節播出後的版本，跟 (抓新) 一樣（v0.3.7）。
    for line in [
        "(19)合成抓節次1800 SOT 18:20:00",
        "（19）合成抓節次1800",
        "00 ( 9 ) 合成抓節次1800",
        "(0)合成抓節次1800",
        "(25)合成抓節次1800",
        "(X/19)合成抓節次1800",
    ] {
        let r = match_slug("合成抓節次1800", line, &refresh());
        assert_eq!(r.status, MatchStatus::KeepRefresh, "{line}");
    }
    // 時間跟文件那行相同＝已經是抓回來的版本。
    let r = match_entry("合成抓節次1800", "18:20:00", "(19)合成抓節次1800 SOT 18:20:00", &refresh());
    assert_eq!(r.status, MatchStatus::InDoc);
    // 沒括號的 00、括號裡 3 位數以上、沒有數字的括號標記都不是抓新。
    for line in ["00 合成抓節次1800", "(2100)合成抓節次1800", "(X/threads)合成抓節次1800", "(YT)合成抓節次1800"] {
        let r = match_slug("合成抓節次1800", line, &refresh());
        assert_eq!(r.status, MatchStatus::Removed, "{line}");
    }
}

#[test]
fn an_untimed_grab_line_in_the_same_show_is_the_same_airing() {
    // v0.3.31，11/16 合成餐廳糾紛1200：工具寫 12:13:00，同事加 (抓新)，製作人把時間改成
    // 12:12:19 —— 同一節，不重寫。
    let kw = crate::config::MarkersConfig::default().refresh_keywords;
    let hm = |h: i64, m: i64| h * 3600 + m * 60;
    // 1300 併入 1200：11:40 ～ 13:55，13:00 再切開。
    let merged = ShowRange { show: "1200".into(), nominal: 12 * 3600, start: hm(11, 40), end: hm(13, 55), splits: vec![hm(13, 0)] };
    let at = |doc: &str, time: &str, r: Option<&ShowRange>| {
        match_entry_in_range("合成餐廳糾紛1200", time, "1200", r, doc, &kw).status
    };
    let doc = "(抓新)(X/threads)合成餐廳糾紛1200 sot 12：13：00  南\n";
    assert_eq!(at(doc, "12:12:19", Some(&merged)), MatchStatus::InDoc, "同一節只是時間微調");
    assert_eq!(at(doc, "12:12:19", None), MatchStatus::KeepRefresh, "不知道節次範圍照舊");
    assert_eq!(at(doc, "13:20:00", Some(&merged)), MatchStatus::KeepRefresh, "合併時段裡 13 點又播一次");
    assert_eq!(at(doc, "12:59:59", Some(&merged)), MatchStatus::InDoc);
    // 硬時間之後、整點之前也算 1200。
    assert_eq!(at("(抓新)合成餐廳糾紛1200 sot 11:50:00\n", "12:30:00", Some(&merged)), MatchStatus::InDoc);
    // 文件那行在範圍外（上一節播的）照舊重抓。
    assert_eq!(at("(抓新)合成餐廳糾紛1200 sot 11:20:00\n", "12:10:00", Some(&merged)), MatchStatus::KeepRefresh);
    // (BS) 跟 (抓新) 同一套。
    assert_eq!(at("(BS)合成餐廳糾紛1200 sot 12:13:00\n", "12:12:19", Some(&merged)), MatchStatus::InDoc);
    // 帶時間的標記照舊看時間到了沒，不看同一節。
    assert_eq!(at("(抓12)合成餐廳糾紛1200 sot 12:13:00\n", "12:12:19", Some(&merged)), MatchStatus::KeepRefresh);
    // 抓新行沒寫時間：照舊直接抓。
    assert_eq!(at("(抓新)合成餐廳糾紛1200\n", "12:12:19", Some(&merged)), MatchStatus::KeepRefresh);
    // 沒合併的節次：1200 是 11:40 ～ 12:55，12:58 已經是 1300。
    let plain = ShowRange { show: "1200".into(), nominal: 12 * 3600, start: hm(11, 40), end: hm(12, 55), splits: vec![] };
    assert_eq!(at("(抓新)合成餐廳糾紛1200 sot 12:58:00\n", "12:12:19", Some(&plain)), MatchStatus::KeepRefresh);
    assert_eq!(at("(抓新)合成餐廳糾紛1200 sot 11:45:00\n", "12:50:00", Some(&plain)), MatchStatus::InDoc);
    // 跨午夜：2400 節 23:55 ～ 00:55，23:58 和 00:20 是同一節。
    let late = ShowRange { show: "2400".into(), nominal: 0, start: -hm(0, 5), end: hm(0, 55), splits: vec![] };
    assert_eq!(at("(抓新)合成餐廳糾紛1200 sot 23:58:00\n", "00:20:00", Some(&late)), MatchStatus::InDoc);
}

#[test]
fn a_grab_mark_with_an_hour_waits_until_the_story_airs_at_or_after_that_hour() {
    // v0.3.20：(抓18) 合成科技異議1200 —— 排在 18:00 以前的節次先不抓。
    let kw = crate::config::MarkersConfig::default().refresh_keywords;
    let doc = "(抓18)合成科技異議1200 SOT 12:47:58 國\n";
    let at = |time: &str| match_entry("合成科技異議1200", time, doc, &kw).status;
    assert_eq!(at("12:47:58"), MatchStatus::InDoc, "同時間＝就是那一版");
    assert_eq!(at("14:20:00"), MatchStatus::InDoc, "還沒到 18 點，先等");
    assert_eq!(at("17:59:59"), MatchStatus::InDoc);
    assert_eq!(at("18:00:00"), MatchStatus::KeepRefresh, "18 點整就抓");
    assert_eq!(at("18:44:00"), MatchStatus::KeepRefresh);
    assert_eq!(at("00:30:00"), MatchStatus::KeepRefresh, "0100 那節在 23 點之後");
    // 卡片沒有累積時間（手動載入）：看它所在的節次。
    let in_show = |show: &str| match_entry_in_show("合成科技異議1200", "", show, doc, &kw).status;
    assert_eq!(in_show("1500"), MatchStatus::InDoc, "1500 節還沒到 18");
    assert_eq!(in_show("1800"), MatchStatus::KeepRefresh);
    assert_eq!(in_show("0100"), MatchStatus::KeepRefresh, "0100 節在 18 之後");
    // 連節次都不知道：照舊直接抓。
    assert_eq!(in_show(""), MatchStatus::KeepRefresh);
    assert_eq!(match_entry("合成科技異議1200", "", doc, &kw).status, MatchStatus::KeepRefresh);
}

#[test]
fn every_way_of_writing_a_grab_hour_is_understood() {
    let kw = crate::config::MarkersConfig::default().refresh_keywords;
    // (寫法, 剛好沒到, 剛好到)
    let cases = [
        ("(抓18)", "17:59:00", "18:00:00"),
        ("抓18 ", "17:59:00", "18:00:00"),
        ("(抓 18)", "17:59:00", "18:00:00"),
        ("抓18後 ", "17:59:00", "18:00:00"),
        ("（抓１８）", "17:59:00", "18:00:00"),
        ("(19)", "18:59:00", "19:00:00"),
        ("(X/19)", "18:59:00", "19:00:00"),
        ("抓新 20後(合成事務所YT) ", "19:59:00", "20:00:00"),
        ("(抓1830)", "18:29:00", "18:30:00"),
        ("(抓23)", "22:59:00", "00:30:00"),
        ("(25)", "00:59:00", "01:00:00"),
        ("(抓0)", "23:59:00", "00:00:00"),
    ];
    for (mark, before, after) in cases {
        let doc = format!("{mark}合成抓節次1200 SOT 12:00:00\n");
        assert_eq!(match_entry("合成抓節次1200", before, &doc, &kw).status, MatchStatus::InDoc, "{mark} {before}");
        assert_eq!(match_entry("合成抓節次1200", after, &doc, &kw).status, MatchStatus::KeepRefresh, "{mark} {after}");
    }
    // 沒有時間的標記：時間不同就抓（不變）。
    for mark in ["(抓新)", "(BS)", "抓新 "] {
        let doc = format!("{mark}合成抓節次1200 SOT 12:00:00\n");
        assert_eq!(match_entry("合成抓節次1200", "12:30:00", &doc, &kw).status, MatchStatus::KeepRefresh, "{mark}");
    }
    // (2100) 沒有「抓」：本來就不是抓新標記，不變。
    let doc = "(2100)合成抓節次1200 SOT 12:00:00\n";
    assert_eq!(match_entry("合成抓節次1200", "22:00:00", doc, &kw).status, MatchStatus::Removed);
}

#[test]
fn slug_with_refresh_keyword_buried_earlier_in_prefix_is_kept() {
    // spec: any non-empty prefix containing the refresh keyword counts, not just
    // an exact "(抓新)" tag -- "抓新 20後(合成事務所YT) " should still match.
    let r = match_slug("合成司法報導1800", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
}

#[test]
fn fullwidth_and_halfwidth_slugs_compare_equal() {
    let r = match_slug("合成保固報導０６００", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn empty_slug_is_to_cut_not_a_false_match() {
    let r = match_slug("", DOC_TEXT, &refresh());
    assert_eq!(r.status, MatchStatus::ToCut);
    assert_eq!(r.matched_line, None);
}

// --- Repeat writes: the last occurrence of a slug is what currently matters ---

const REPEAT_DOC: &str = "\
(抓新)合成寵物糾紛1100 slive 11:02:06
合成活動花絮1100 TEL 11:07:43 中
合成寵物糾紛1100 slive 11:02:06
";

#[test]
fn once_this_tool_has_written_the_plain_line_the_slug_reads_as_already_in_the_doc() {
    // Screenshot scenario: the original (抓新) request line is still first, but a
    // second, unprefixed occurrence was appended by this tool's own write-back.
    // The first-line-wins rule used to keep reporting KeepRefresh forever and
    // re-append the story on every re-run; the last line is what is actually true.
    let r = match_slug("合成寵物糾紛1100", REPEAT_DOC, &refresh());
    assert_eq!(r.status, MatchStatus::InDoc);
    assert_eq!(r.matched_line.as_deref(), Some("合成寵物糾紛1100 slive 11:02:06"));
}

#[test]
fn a_fresh_refresh_tag_appended_after_a_plain_line_asks_for_a_re_paste_again() {
    // The reverse direction: a story already written plain, then someone adds a
    // new (抓新) request below it. The last line must win here too.
    let doc = "合成寵物糾紛1100 slive 11:02:06\n(抓新)合成寵物糾紛1100 slive 11:02:06\n";
    let r = match_slug("合成寵物糾紛1100", doc, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
}

#[test]
fn three_occurrences_still_resolve_on_the_last_one_not_a_count() {
    let doc = "\
(抓新)重播新聞0900 SOT 09:00:00
重播新聞0900 SOT 09:00:00
03 重播新聞0900 SOT 09:00:00
";
    let r = match_slug("重播新聞0900", doc, &refresh());
    assert_eq!(r.status, MatchStatus::Removed);
    assert_eq!(r.matched_line.as_deref(), Some("03 重播新聞0900 SOT 09:00:00"));
}

#[test]
fn a_grab_new_line_for_the_same_time_reads_as_already_in_the_doc() {
    // Stale scrape: only the producer's request is there, not our written-back
    // line. The entry still at 12:40:00 is the version that line is about.
    let doc = "(抓新) 合成重貼新聞1200 SOT 12:40:00 生活\n";
    let r = match_entry("合成重貼新聞1200", "12:40:00", doc, &refresh());
    assert_eq!(r.status, MatchStatus::InDoc);
    assert!(r.matched_line.is_some(), "must read as already in the doc, not as new");
}

#[test]
fn a_grab_new_line_for_a_different_time_still_asks_for_a_re_paste() {
    let doc = "(抓新) 合成重貼新聞1200 SOT 12:40:00 生活\n";
    let r = match_entry("合成重貼新聞1200", "13:05:10", doc, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
    // Single-digit hours and fullwidth colons still compare.
    let doc = "(抓新) 合成重貼新聞0900 SOT 9：05：00\n";
    assert_eq!(match_entry("合成重貼新聞0900", "09:05:00", doc, &refresh()).status, MatchStatus::InDoc);
}

#[test]
fn a_bs_tag_works_like_grab_new_with_the_default_keywords() {
    // v0.3.19：稿件看不出來、棚內臨時改主播口述的，製作人在 slug 前面標 (BS)。
    // 同一個時間＝已經在文件；下一次換了時間（照常播 SOT）要重抓。
    let kw = crate::config::MarkersConfig::default().refresh_keywords;
    let doc = "(BS)合成社福說明1500 SOT 16:38:13\n";
    assert_eq!(match_entry("合成社福說明1500", "16:38:13", doc, &kw).status, MatchStatus::InDoc);
    assert_eq!(match_entry("合成社福說明1500", "17:12:40", doc, &kw).status, MatchStatus::KeepRefresh);
    // 小寫、全形、括號前後有空白都算。
    for doc in ["(bs) 合成社福說明1500 SOT 16:38:13\n", "（ＢＳ）合成社福說明1500 SOT 16:38:13\n"] {
        assert_eq!(match_entry("合成社福說明1500", "17:12:40", doc, &kw).status, MatchStatus::KeepRefresh, "{doc}");
    }
    // slug 後面的樣式欄寫 BS 不是標記：前綴是 03，照樣算已處理。
    let doc = "03 合成開幕報導0600 BS 06:08:32\n";
    assert_eq!(match_entry("合成開幕報導0600", "07:00:00", doc, &kw).status, MatchStatus::Removed);
}

#[test]
fn a_grab_new_line_without_a_time_keeps_the_slug_only_rule() {
    let doc = "(抓新) 合成重貼新聞1200\n";
    let r = match_entry("合成重貼新聞1200", "12:40:00", doc, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
}

#[test]
fn date_and_time_divider_lines_never_falsely_match_a_real_slug() {
    let r = match_slug("0807", DOC_TEXT, &refresh());
    // "0807" is a substring of the date divider "========0807========";
    // the divider itself has no real slug semantics but the substring search
    // will still find it -- prefix is "========" (non-empty, no refresh
    // keyword), so it resolves to Removed rather than crashing or panicking.
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn numbered_or_hyphenated_sibling_slug_does_not_match_shorter_slug() {
    for line in [
        "某案1800-1 SOT 18:05:00",
        "某案1800－1 SOT 18:05:00",
        "某案18001 SOT 18:05:00",
    ] {
        let r = match_slug("某案1800", line, &refresh());
        assert_eq!(r.status, MatchStatus::ToCut, "{line}");
        assert_eq!(r.matched_line, None, "{line}");
    }
    // 同案兄弟稿寫在下面，不能蓋掉上面真正的這則。
    let doc = "某案1800 SOT 18:00:00\n03 某案1800-1 SOT 18:05:00\n";
    let r = match_slug("某案1800", doc, &refresh());
    assert_eq!(r.status, MatchStatus::InDoc);
    assert_eq!(r.matched_line.as_deref(), Some("某案1800 SOT 18:00:00"));
}

#[test]
fn style_or_bracket_directly_after_slug_still_matches() {
    for line in [
        "某案1800短sot 18:05:00",
        "某案1800SOT 18:05:00",
        "某案1800(重) SOT 18:05:00",
        "某案1800（獨） SOT 18:05:00",
    ] {
        let r = match_slug("某案1800", line, &refresh());
        assert_eq!(r.status, MatchStatus::InDoc, "{line}");
    }
}

#[test]
fn hashtag_keyword_line_is_ignored_and_does_not_override_grab_new() {
    let doc = "別的稿1800 SOT 18:05:00\n標題\n#某案1800 #台北\n";
    assert_eq!(match_slug("某案1800", doc, &refresh()).status, MatchStatus::ToCut);

    let fullwidth = "別的稿1800 SOT 18:05:00\n標題\n  ＃某案1800 #台北\n";
    assert_eq!(match_slug("某案1800", fullwidth, &refresh()).status, MatchStatus::ToCut);

    let grab_doc = "(抓新)某案1800 SOT 18:00:00\n標題\n#某案1800 #台北\n";
    let r = match_entry("某案1800", "18:30:00", grab_doc, &refresh());
    assert_eq!(r.status, MatchStatus::KeepRefresh);
    assert_eq!(r.matched_line.as_deref(), Some("(抓新)某案1800 SOT 18:00:00"));
}

#[test]
fn prior_refresh_count_tracks_grab_new_lines_before_latest_match() {
    let kw = crate::config::MarkersConfig::default().refresh_keywords;
    // 只有 (抓新) 行、尚未重寫：命中行本身就在 index 0，prior_refresh_count = 0。
    let doc_waiting = "(抓新)合成運勢重播1200 SOT 12:26:40 生\n";
    let r0 = match_entry_in_show("合成運勢重播1200", "13:39:11", "1200", doc_waiting, &kw);
    assert_eq!(r0.status, MatchStatus::KeepRefresh);
    assert_eq!(r0.prior_refresh_count, 0);

    // 兩行 (抓新)、第 2 行尚未重寫：命中第 2 行 KeepRefresh，prior_refresh_count = 1。
    let doc_waiting_second = concat!(
        "(抓新)合成運勢重播1200 SOT 12:26:40 生\n",
        "(抓新)合成運勢重播1200 重播 13:39:11 生\n",
    );
    let r0_second = match_entry_in_show("合成運勢重播1200", "13:50:00", "1200", doc_waiting_second, &kw);
    assert_eq!(r0_second.status, MatchStatus::KeepRefresh);
    assert_eq!(r0_second.prior_refresh_count, 1);

    // 下方已出現重播新行（未領稿 InDoc）：上面有 1 行 (抓新)。
    let doc_rewritten = concat!(
        "(抓新)合成運勢重播1200 SOT 12:26:40 生\n",
        "標題一\n",
        "合成運勢重播1200 重播 13:39:11 生\n",
        "標題一\n",
        "#合成運勢重播1200\n",
    );
    let r1 = match_entry_in_show("合成運勢重播1200", "13:39:11", "1200", doc_rewritten, &kw);
    assert_eq!(r1.status, MatchStatus::InDoc);
    assert!(r1.same_show_in_doc);
    assert_eq!(r1.prior_refresh_count, 1);

    // 同事已領稿加 AB 前綴（Removed + same_show_in_doc）：同樣為 1。
    let doc_claimed = concat!(
        "(抓新)合成運勢重播1200 SOT 12:26:40 生\n",
        "標題一\n",
        "AB   合成運勢重播1200 重播 13:39:11 生\n",
    );
    let r2 = match_entry_in_show("合成運勢重播1200", "13:39:11", "1200", doc_claimed, &kw);
    assert_eq!(r2.status, MatchStatus::Removed);
    assert!(r2.same_show_in_doc);
    assert_eq!(r2.prior_refresh_count, 1);

    // 經歷第二次 (抓新) 與重寫：prior_refresh_count = 2。
    let doc_twice = concat!(
        "(抓新)合成運勢重播1200 SOT 12:26:40 生\n",
        "(抓新)合成運勢重播1200 重播 13:39:11 生\n",
        "AB   合成運勢重播1200 重播 13:50:00 生\n",
    );
    let r3 = match_entry_in_show("合成運勢重播1200", "13:50:00", "1200", doc_twice, &kw);
    assert_eq!(r3.status, MatchStatus::Removed);
    assert!(r3.same_show_in_doc);
    assert_eq!(r3.prior_refresh_count, 2);

    // 跨天命中（previous 段落）不計入 prior_refresh_count。
    let days = crate::doc_match::day_sections(
        concat!(
            "========1229========\n",
            "(抓新)合成運勢重播1200 SOT 12:00:00\n",
            "標題甲\n",
            "00 合成運勢重播1200 SOT 12:30:00\n",
            "標題甲\n",
            "========1230========\n",
        ),
        "1230",
        "1229",
    );
    let q = crate::doc_match::EntryQuery {
        slug: "合成運勢重播1200",
        time: "12:30:00",
        title: "標題甲",
        show: "1200",
        range: None,
        divider_position: crate::config::DividerPosition::After,
    };
    let r_cross = crate::doc_match::match_in_days(q, &days, "", &kw, Some(&[]));
    assert!(r_cross.cross_day);
    assert_eq!(r_cross.prior_refresh_count, 0);
}
