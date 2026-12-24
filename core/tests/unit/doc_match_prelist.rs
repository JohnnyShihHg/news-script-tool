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
const DOC: &str = "==========1112\n昨天的稿1800 SOT 18:00:00\n\n==========1113\n（X）合成早班車禍0600\t短sot\n（X）合成店家爭議0630\t短sot\n\n==== 07 ====\n(x)合成餐飲話題0700 短sot 07:02:00\n";

#[test]
fn a_date_divider_without_trailing_equals_is_still_a_date_divider() {
    let days = day_sections(DOC, "1113", "1112");
    assert!(days.today.as_deref().unwrap().contains("合成早班車禍0600"));
    assert!(!days.previous.as_deref().unwrap().contains("合成早班車禍0600"), "預列稿不能被算成前一天的");
    // 原本的寫法照樣認得；節次分隔線、不像日期的不算。
    assert_eq!(date_divider("＝＝＝＝＝1113＝＝＝＝＝").as_deref(), Some("1113"));
    assert_eq!(date_divider("========0807========").as_deref(), Some("0807"));
    assert_eq!(date_divider("==== 07 ===="), None);
    assert_eq!(date_divider("=====1800"), None);
}

#[test]
fn a_prelisted_x_story_is_written_once_with_x_then_counts_as_handled() {
    let days = day_sections(DOC, "1113", "1112");
    let r = match_in_days(q("合成早班車禍0600", "07:09:45"), &days, DOC, &kw(), None);
    assert_eq!(r.status, MatchStatus::PreListed);
    // 寫進去之後（07 那節，前面 (X)、有時間），最後一行是它：已處理，不再寫。
    let after = format!("{DOC}\n(X)合成早班車禍0600 短sot 07:09:45\n危險！未禮讓直行\n");
    let days = day_sections(&after, "1113", "1112");
    let r = match_in_days(q("合成早班車禍0600", "08:15:00"), &days, &after, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn a_prelisted_tel_story_behaves_like_any_other_prelisted_story() {
    // 預列區手打成 (TEL)(X) 也認得是預列；工具寫成 (TEL)(X) 之後一樣算已處理。
    let doc = DOC.replace("（X）合成店家爭議0630", "(TEL)(X)合成店家爭議0630");
    let days = day_sections(&doc, "1113", "1112");
    let r = match_in_days(q("合成店家爭議0630", "07:20:00"), &days, &doc, &kw(), None);
    assert_eq!(r.status, MatchStatus::PreListed);
    let after = format!("{doc}\n(TEL)(X)合成店家爭議0630 SL 07:20:00\n標題\n");
    let days = day_sections(&after, "1113", "1112");
    let r = match_in_days(q("合成店家爭議0630", "08:15:00"), &days, &after, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
}

#[test]
fn only_the_prelist_area_and_only_an_x_prefix_count() {
    let days = day_sections(DOC, "1113", "1112");
    // 節次裡的 (x) 照舊是已剔除。
    let r = match_in_days(q("合成餐飲話題0700", "07:30:00"), &days, DOC, &kw(), None);
    assert_eq!(r.status, MatchStatus::Removed);
    // 預列區裡沒有 (X) 的乾淨行＝已在文件；其他標記照舊已剔除。
    let doc = "==========1113\n合成早班車禍0600\t短sot\n(勿上網)合成店家爭議0630\t短sot\n==== 07 ====\n";
    let days = day_sections(doc, "1113", "1112");
    assert_eq!(match_in_days(q("合成早班車禍0600", "07:09:45"), &days, doc, &kw(), None).status, MatchStatus::InDoc);
    assert_eq!(match_in_days(q("合成店家爭議0630", "07:29:07"), &days, doc, &kw(), None).status, MatchStatus::Removed);
}

#[test]
fn the_prelist_goes_in_only_when_todays_section_is_still_empty() {
    let parts = vec![WritePart { text: "(X)合成早班車禍0600 短sot 07:09:45\n標題".into(), slug: Some("合成早班車禍0600".into()) }];
    let prelist = vec!["(X)合成早班車禍0600\t短sot".to_string(), "(X)合成馬路驚險0700\t短sot".to_string()];
    let header = Some("＝＝＝＝＝1113＝＝＝＝＝");
    // 還沒有今天的段落：日期分隔線 → 預列清單 → 內容。
    let doc = "==========1112\n昨天的稿1800\n";
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
    assert_eq!(out.text, "＝＝＝＝＝1113＝＝＝＝＝\n(X)合成早班車禍0600\t短sot\n(X)合成馬路驚險0700\t短sot\n\n(X)合成早班車禍0600 短sot 07:09:45\n標題");
    // 今天的段落有分隔線但還是空的：一樣補。
    let doc = "==========1112\n昨天的稿1800\n==========1113\n\n";
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, doc, "1113", "1112", &kw());
    assert!(out.text.starts_with("(X)合成早班車禍0600\t短sot\n(X)合成馬路驚險0700"), "{}", out.text);
    // 已經有人手補（今天的段落有內容）：不放。
    let out = filter_write_parts_with_prelist(&parts, header, &prelist, DOC, "1113", "1112", &kw());
    assert!(!out.text.contains("合成馬路驚險"), "{}", out.text);
    // 文件完全沒有日期分隔線：不放。
    let out = filter_write_parts_with_prelist(&parts, None, &prelist, "隨便的內容\n", "1113", "1112", &kw());
    assert!(!out.text.contains("合成馬路驚險"));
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

#[test]
fn p0_5_after_mode_timed_x_line_is_removed_not_prelisted() {
    use crate::config::DividerPosition::{After, Before};
    let head = "==========1223==========\n(X)合成預列甲0700 短sot 07:09:45\n昨天標題\n==== 07 ====\n\n==========1224==========\n";
    let written = format!(
        "{head}(X)合成預列甲0700\t短sot\n(X)合成預列乙0730\t短sot\n\n(X)合成預列甲0700 短sot 07:09:45\n標題\n\n內文。\n"
    );
    let days = day_sections(&written, "1224", "1223");
    let query = |slug: &'static str, time: &'static str, pos| EntryQuery {
        slug,
        time,
        title: "標題",
        show: "0700",
        range: None,
        divider_position: pos,
    };

    // after 模式下尚未寫出 07 分隔線：已寫入帶時間的 (X) 稿不論換 key、重開、第二台比對或時間微調都必須算 Removed，不能再被誤判為預列。
    for t in ["07:09:45", "07:11:30", ""] {
        assert_eq!(
            match_in_days(query("合成預列甲0700", t, After), &days, &written, &kw(), None).status,
            MatchStatus::Removed,
            "after 模式帶時間 (X) 行（時間 {t:?}）不得再判為預列"
        );
    }
    // 還沒寫入的無時間預列稿在 before/after 皆仍為 PreListed。
    for pos in [Before, After] {
        assert_eq!(
            match_in_days(query("合成預列乙0730", "07:31:00", pos), &days, &written, &kw(), None).status,
            MatchStatus::PreListed
        );
    }
    // 同事對已寫入的稿手動加上 (X)（無分隔線的 after 模式）也是 Removed。
    let manual_x = format!("{head}(X)合成臨時稿0700 SOT 07:12:00\n標題\n");
    let manual_days = day_sections(&manual_x, "1224", "1223");
    assert_eq!(
        match_in_days(query("合成臨時稿0700", "07:12:00", After), &manual_days, &manual_x, &kw(), None).status,
        MatchStatus::Removed
    );
    // 全形 (Ｘ)、單數時 7:09:45、(TEL)(X)、跨午夜 24:09:45 帶時間者一律不算預列。
    for line in [
        "（Ｘ）合成預列甲0700 短sot 07:09:45",
        "(x)合成預列甲0700\t短sot\t7:09:45",
        "(TEL)(X)合成預列甲0700 SL 07:09:45",
        "(X)合成預列甲0700 短sot 24:09:45 生活",
    ] {
        let doc = format!("{head}(X)合成預列甲0700\t短sot\n\n{line}\n標題\n");
        let d = day_sections(&doc, "1224", "1223");
        assert_eq!(
            match_in_days(query("合成預列甲0700", "07:09:45", After), &d, &doc, &kw(), None).status,
            MatchStatus::Removed,
            "變體行 {line} 不得判為預列"
        );
    }
    // before 模式正常維持 Removed。
    let before_doc = format!("{head}(X)合成預列甲0700\t短sot\n\n==== 07 ====\n\n(X)合成預列甲0700 短sot 07:09:45\n標題\n");
    let before_days = day_sections(&before_doc, "1224", "1223");
    assert_eq!(
        match_in_days(query("合成預列甲0700", "07:09:45", Before), &before_days, &before_doc, &kw(), None).status,
        MatchStatus::Removed
    );
}
