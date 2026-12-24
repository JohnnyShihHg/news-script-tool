use super::*;

fn refresh() -> Vec<String> {
    vec!["抓新".to_string(), "抓".to_string()]
}

/// 跟 `buildOutputText` 一模一樣的形狀：表頭、標題、空一行、內文、關鍵字（可以是空的）。
fn entry(slug: &str, title: &str, body: &str, keywords: &str) -> WritePart {
    let text = [format!("{slug} SOT 18:00:00 生活"), title.to_string(), String::new(), body.to_string(), keywords.to_string()]
        .join("\n");
    WritePart { text, slug: Some(slug.to_string()) }
}

fn divider(text: &str) -> WritePart {
    WritePart { text: text.to_string(), slug: None }
}

fn filter(parts: &[WritePart], doc: &str) -> WriteFilter {
    filter_write_parts(parts, None, doc, "1109", "1108", &refresh())
}

const DAY: &str = "==========1109==========\n";

#[test]
fn a_hand_typed_divider_for_the_same_hour_counts_as_already_there() {
    // 11/15 17:48：文件裡是同事手打的 ===17===，工具又補了一條 ==== 17 ====。
    let parts = [divider("==== 17 ===="), entry("合成倒樹1700", "標題", "內文。", "#k")];
    for existing in ["===17===", "==== 17 ====", "=====1700", "＝＝＝17＝＝＝", "=== 17"] {
        let doc = format!("{DAY}{existing}\n別的稿1700 SOT 17:00:00\n");
        let out = filter(&parts, &doc);
        assert!(!out.text.contains("==== 17 ===="), "{existing}: {:?}", out.text);
        assert!(out.text.contains("合成倒樹1700"), "{existing}");
    }
    // 別的小時、節目名稱不同、日期分隔線都不算同一條。
    for other in ["===16===", "==== 17 關鍵時刻 ====", "==========1109"] {
        let doc = format!("{DAY}{other}\n");
        assert!(filter(&parts, &doc).text.starts_with("==== 17 ===="), "{other}");
    }
    assert_eq!(show_divider_key("=======0900").as_deref(), Some("09|"));
    assert_eq!(show_divider_key("==== 22 關鍵時刻 ====").as_deref(), Some("22|關鍵時刻"));
    assert_eq!(show_divider_key("==========1115"), None, "日期分隔線");
    assert_eq!(show_divider_key("===== 報時 ====="), None);
}

#[test]
fn an_entry_the_other_machine_already_wrote_is_dropped_whole() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲"), entry("合成乙", "標題乙", "內文乙。", "#乙")];
    let doc = format!("{DAY}合成甲 SOT 18:00:00 生活\n標題甲\n\n內文甲。\n#甲");
    let out = filter(&parts, &doc);
    assert_eq!(out.dropped, vec!["合成甲".to_string()]);
    assert!(out.text.contains("合成乙") && out.text.contains("內文乙。"));
    assert!(!out.text.contains("合成甲") && !out.text.contains("內文甲。"), "{:?}", out.text);
}

#[test]
fn a_dropped_entry_without_keywords_leaves_no_orphan_body() {
    // 2026/11/10 08:38～08:40：勿上網的稿沒有關鍵字，內文是單獨一行，以前表頭被濾掉
    // 之後內文會被當成分隔線留下來，單獨寫進文件。
    let parts = [
        entry("合成深夜糾紛0630", "合成深夜按鈴爭執", "鄰居說男子半夜到處按電鈴。", ""),
        entry("合成國道爆胎0730", "合成國道車輛爆胎", "國道上一輛貨車突然爆胎。", ""),
    ];
    let doc = format!("{DAY}合成深夜糾紛0630 短sot\n合成國道爆胎0730 短sot\n");
    let out = filter(&parts, &doc);
    assert_eq!(out.text, "", "整則都在文件裡，連內文都不能留下：{:?}", out.text);
    assert_eq!(out.dropped, vec!["合成深夜糾紛0630".to_string(), "合成國道爆胎0730".to_string()]);
}

#[test]
fn entries_with_keywords_are_filtered_too() {
    // v0.3.12 對有關鍵字的一般稿會算出兩倍條目數、整份放棄過濾。
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲 #乙")];
    let out = filter(&parts, &format!("{DAY}合成甲 SOT 17:55:00 生活"));
    assert_eq!((out.text.as_str(), out.dropped.len()), ("", 1));
}

#[test]
fn nothing_is_dropped_when_the_doc_has_none_of_them() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲"), entry("合成乙", "標題乙", "內文乙。", "")];
    let out = filter(&parts, DAY);
    let expected = format!("{}\n\n{}", parts[0].text, parts[1].text);
    assert_eq!(out.text, expected, "沒有重複就要原樣寫出，跟以前串起來的文字一模一樣");
    assert!(out.dropped.is_empty());
}

#[test]
fn a_marked_or_refresh_line_is_not_treated_as_already_written() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
    // 前面有標記（已剔除）、要求重貼，都不是對方剛寫好的那一筆。
    for doc in [format!("{DAY}(x)合成甲 短sot"), format!("{DAY}(抓新) 合成甲 SOT 17:00:00")] {
        let out = filter(&parts, &doc);
        assert_eq!(out.text, parts[0].text, "{doc}");
        assert!(out.dropped.is_empty());
    }
}

#[test]
fn yesterdays_plain_line_does_not_block_todays_story() {
    // 18:00 的稿隔天早上重播：昨天文件裡同 slug 的乾淨一行，不能讓今天的稿被濾掉。
    let parts = [entry("合成重播隔日1800", "標題", "內文。", "#k")];
    let doc = "==========1108==========\n合成重播隔日1800 SOT 18:06:30 國\n==========1109==========\n別的稿 SOT 06:00:00\n";
    let out = filter(&parts, doc);
    assert_eq!(out.text, parts[0].text);
    assert!(out.dropped.is_empty());
}

#[test]
fn without_any_date_divider_the_whole_doc_is_searched() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
    let out = filter(&parts, "合成甲 SOT 18:00:00 生活");
    assert_eq!(out.text, "");
}

#[test]
fn a_divider_already_in_todays_section_is_dropped_but_yesterdays_does_not_count() {
    let parts = [divider("==== 18 ===="), entry("合成甲", "標題甲", "內文甲。", "#甲"), divider("==== 19 ====")];
    let doc = "==========1108==========\n==== 19 ====\n==========1109==========\n==== 18 ====\n舊的東西";
    let out = filter(&parts, doc);
    assert_eq!(out.dropped, vec!["==== 18 ====".to_string()]);
    assert!(out.text.ends_with("==== 19 ===="), "昨天的 19 不算，今天的要寫：{:?}", out.text);
    assert!(!out.text.contains("==== 18 ===="));
    assert!(out.text.starts_with("合成甲"));
}

#[test]
fn a_divider_with_a_program_line_is_judged_block_by_block() {
    let parts = [divider("==== 22 ====\n\n==== 22 關鍵時刻 ====")];
    let doc = "==========1109==========\n==== 22 ====\n";
    let out = filter(&parts, doc);
    assert_eq!(out.text, "==== 22 關鍵時刻 ====");
    assert_eq!(out.dropped, vec!["==== 22 ====".to_string()]);
}

#[test]
fn everything_already_there_leaves_nothing_to_write() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
    let out = filter_write_parts(&parts, Some("==========1109=========="), &format!("{DAY}合成甲 SOT"), "1109", "1108", &refresh());
    assert_eq!(out.text, "", "日期標題不會單獨寫");
    assert_eq!(out.dropped, vec!["合成甲".to_string()]);
}

#[test]
fn the_date_header_goes_first_only_while_todays_section_is_missing() {
    let parts = [entry("合成甲", "標題甲", "內文甲。", "#甲")];
    let h = "==========1110==========";
    // 文件裡還沒有今天（1110）的段落：補日期標題，跟內容只隔一個換行。
    let out = filter_write_parts(&parts, Some(h), DAY, "1110", "1109", &refresh());
    assert_eq!(out.text, format!("{h}\n{}", parts[0].text));
    // 另一台已經補過了：不重複補。
    let doc = format!("{DAY}{h}\n別的稿");
    let out = filter_write_parts(&parts, Some(h), &doc, "1110", "1109", &refresh());
    assert_eq!(out.text, parts[0].text);
}

#[test]
fn blank_parts_are_ignored() {
    let parts = [WritePart { text: "  \n".into(), slug: Some("被取消勾選的".into()) }, entry("合成甲", "標題甲", "內文甲。", "")];
    let out = filter(&parts, DAY);
    assert_eq!(out.text, parts[1].text);
    assert!(out.dropped.is_empty());
    assert!(out.dropped_slugs.is_empty());
    assert!(out.dropped_indices.is_empty());
}

#[test]
fn dropped_slugs_and_indices_exclude_dividers_and_blank_parts() {
    let parts = [
        divider("==== 18 ===="),
        WritePart { text: " \n".into(), slug: Some("空白稿件".into()) },
        entry("合成甲1800", "標題甲", "內文甲。", "#甲"),
        entry("合成乙1800", "標題乙", "內文乙。", "#乙"),
        divider("==== 19 ===="),
    ];
    let doc = format!("{DAY}==== 18 ====\n合成甲1800 SOT 18:01:00 生活\n");
    let out = filter(&parts, &doc);
    assert_eq!(out.dropped, vec!["==== 18 ====".to_string(), "合成甲1800".to_string()]);
    assert_eq!(out.dropped_slugs, vec!["合成甲1800".to_string()]);
    assert_eq!(out.dropped_indices, vec![2]);
    assert!(!out.text.contains("==== 18 ===="));
    assert!(out.text.contains("合成乙1800"));
    assert!(out.text.contains("==== 19 ===="));
}

#[test]
fn whole_batch_dropped_preserves_dropped_slugs_and_indices() {
    let parts = [
        divider("==== 18 ===="),
        entry("合成甲1800", "標題甲", "內文甲。", "#甲"),
        entry("合成乙1800", "標題乙", "內文乙。", "#乙"),
    ];
    let doc = format!("{DAY}==== 18 ====\n合成甲1800 SOT 18:01:00\n合成乙1800 SOT 18:02:00\n");
    let out = filter(&parts, &doc);
    assert_eq!(out.text, "");
    assert_eq!(
        out.dropped,
        vec!["==== 18 ====".to_string(), "合成甲1800".to_string(), "合成乙1800".to_string()]
    );
    assert_eq!(out.dropped_slugs, vec!["合成甲1800".to_string(), "合成乙1800".to_string()]);
    assert_eq!(out.dropped_indices, vec![1, 2]);
}

#[test]
fn all_stories_dropped_with_kept_divider_tracks_story_indices_only() {
    let parts = [
        entry("合成甲1800", "標題甲", "內文甲。", "#甲"),
        divider("==== 19 ===="),
    ];
    let doc = format!("{DAY}合成甲1800 SOT 18:01:00\n");
    let out = filter(&parts, &doc);
    assert_eq!(out.text, "==== 19 ====");
    assert_eq!(out.dropped, vec!["合成甲1800".to_string()]);
    assert_eq!(out.dropped_slugs, vec!["合成甲1800".to_string()]);
    assert_eq!(out.dropped_indices, vec![0]);
}
