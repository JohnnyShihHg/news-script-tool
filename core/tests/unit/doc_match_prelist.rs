use super::*;

fn kw() -> Vec<String> {
    crate::config::MarkersConfig::default().refresh_keywords
}

fn q<'a>(slug: &'a str, time: &'a str) -> EntryQuery<'a> {
    EntryQuery {
        slug,
        time,
        title: "標題",
        show: "0700",
        range: None,
        divider_position: crate::config::DividerPosition::Before,
    }
}

/// 11/13 實際的文件：手打的日期分隔線後面沒有等號，下面是早班預列的 (X) 稿。
const DOC: &str = "==========1112\n昨天的稿1800 SOT 18:00:00\n\n==========1113\n（X）高雄兩撞車0600\t短sot\n（X）亂搞調味料0630\t短sot\n\n==== 07 ====\n(x)餐廳蹭仁勳0700 短sot 07:02:00\n";

#[test]
fn a_date_divider_without_trailing_equals_is_still_a_date_divider() {
    let days = day_sections(DOC, "1113", "1112");
    assert!(days.today.as_deref().unwrap().contains("高雄兩撞車0600"));
    assert!(!days.previous.as_deref().unwrap().contains("高雄兩撞車0600"), "預列稿不能被算成前一天的");
    // 原本的寫法照樣認得；節次分隔線、不像日期的不算。
    assert_eq!(date_divider("＝＝＝＝＝1113＝＝＝＝＝").as_deref(), Some("1113"));
    assert_eq!(date_divider("========0807========").as_deref(), Some("0807"));
    assert_eq!(date_divider("==== 07 ===="), None);
    assert_eq!(date_divider("=====1800"), None);
}

#[test]
fn a_prelisted_x_story_is_written_once_with_x_then_counts_as_handled() {
    let days = day_sections(DOC, "1113", "1112");
    let r = match_in_days(q("高雄兩撞車0600", "07:09:45"), &days, DOC, &kw(), None);
    assert_eq!(r.status, MatchStatus::PreListed);
    // 寫進去之後（07 那節，前面 (X)、有時間），最後一行是它：已處理，不再寫。
    let after = format!("{DOC}\n(X)高雄兩撞車0600 短sot 07:09:45\n危險！未禮讓直行\n");
    let days = day_sections(&after, "1113", "1112");
    let r = match_in_days(q("高雄兩撞車0600", "08:15:00"), &days, &after, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn a_prelisted_tel_story_behaves_like_any_other_prelisted_story() {
    // 預列區手打成 (TEL)(X) 也認得是預列；工具寫成 (TEL)(X) 之後一樣算已處理。
    let doc = DOC.replace("（X）亂搞調味料0630", "(TEL)(X)亂搞調味料0630");
    let days = day_sections(&doc, "1113", "1112");
    let r = match_in_days(q("亂搞調味料0630", "07:20:00"), &days, &doc, &kw(), None);
    assert_eq!(r.status, MatchStatus::PreListed);
    let after = format!("{doc}\n(TEL)(X)亂搞調味料0630 SL 07:20:00\n標題\n");
    let days = day_sections(&after, "1113", "1112");
    let r = match_in_days(q("亂搞調味料0630", "08:15:00"), &days, &after, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn only_the_prelist_area_and_only_an_x_prefix_count() {
    let days = day_sections(DOC, "1113", "1112");
    // 節次裡的 (x) 照舊是已剔除。
    let r = match_in_days(q("餐廳蹭仁勳0700", "07:30:00"), &days, DOC, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
    // 預列區裡沒有 (X) 的乾淨行＝已在文件；其他標記照舊已剔除。
    let doc = "==========1113\n高雄兩撞車0600\t短sot\n(勿上網)亂搞調味料0630\t短sot\n==== 07 ====\n";
    let days = day_sections(doc, "1113", "1112");
    assert_eq!(match_in_days(q("高雄兩撞車0600", "07:09:45"), &days, doc, &kw(), None).status, MatchStatus::InDoc);
    assert_eq!(match_in_days(q("亂搞調味料0630", "07:29:07"), &days, doc, &kw(), None).status, MatchStatus::Removed);
}

#[test]
fn the_prelist_goes_in_only_when_todays_section_is_still_empty() {
    let parts = vec![WritePart { text: "(X)高雄兩撞車0600 短sot 07:09:45\n標題".into(), slug: Some("高雄兩撞車0600".into()) }];
    let prelist = vec!["(X)高雄兩撞車0600\t短sot".to_string(), "(X)女亂竄馬路0700\t短sot".to_string()];
    let header = Some("＝＝＝＝＝1113＝＝＝＝＝");
    // 還沒有今天的段落：日期分隔線 → 預列清單 → 內容。
    let doc = "==========1112\n昨天的稿1800\n";
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
    assert_eq!(out.text, "＝＝＝＝＝1113＝＝＝＝＝\n(X)高雄兩撞車0600\t短sot\n(X)女亂竄馬路0700\t短sot\n\n(X)高雄兩撞車0600 短sot 07:09:45\n標題");
    // 今天的段落有分隔線但還是空的：一樣補。
    let doc = "==========1112\n昨天的稿1800\n==========1113\n\n";
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
    assert!(out.text.starts_with("(X)高雄兩撞車0600\t短sot\n(X)女亂竄馬路0700"), "{}", out.text);
    // 已經有人手補（今天的段落有內容）：不放。
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, DOC, "1113", "1112", &kw());
    assert!(!out.text.contains("女亂竄馬路"), "{}", out.text);
    // 文件完全沒有日期分隔線：不放。
    let out = filter_write_parts_with_prelist(&parts, None, &prelist, "隨便的內容\n", "1113", "1112", &kw());
    assert!(!out.text.contains("女亂竄馬路"));
}

#[test]
fn prelist_x_line_does_not_block_time_correction() {
    let doc = "==========1113\n(X)合成預列0700\t短sot\n==== 07 ====\n(X)合成預列0700 短sot 07:09:45\n標題\n";
    let rows = vec![TimeRow {
        show: "0700".into(),
        slug: "合成預列0700".into(),
        time: "07:10:30".into(),
        nominal: 7 * 3600,
        start: 7 * 3600 - 600,
        end: 8 * 3600,
    }];
    let plan = plan_time_corrections(doc, "1113", &rows, &kw(), 10);
    assert_eq!(plan.corrections.len(), 1, "skips={:?}", plan.skips);
    assert_eq!(plan.corrections[0].old_time, "07:09:45");
    assert_eq!(plan.corrections[0].new_time, "07:10:30");
}
