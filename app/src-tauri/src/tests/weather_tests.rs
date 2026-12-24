use super::*;

#[test]
fn only_the_two_agreed_name_rules_match() {
    assert_eq!(weather_rank("淑麗報氣象0822"), Some(("0822", 1)));
    assert_eq!(weather_rank("代班報氣象0822"), Some(("0822", 2)));
    assert_eq!(weather_rank("淑麗報氣象0722"), Some(("0722", 1)));
    assert_eq!(weather_rank("代班報氣象0722"), Some(("0722", 2)));
    assert_eq!(weather_rank("淑麗報其他0822"), None);
    assert_eq!(weather_rank("淑麗報氣象1000"), None);
    assert_eq!(weather_rank("淑麗報氣象0643"), None);
    assert_eq!(weather_rank("氣象署講雨1100"), None);
}

#[test]
fn extracts_the_one_outlook_from_cwa_javascript() {
    let js = r#"var W01_TIME = ["中央氣象署氣象報告", "115年9月21日5時發布"];
var W01_Content = ["颱風資訊", "今、明(21日、22日)兩天臺灣各地多雲到晴，<br>午後有雨。", "海上強風特報"];
"#;
    assert_eq!(
        parse_outlook(js),
        Ok(Outlook {
            date: "2026-09-21".into(),
            body: "今、明(21日、22日)兩天臺灣各地多雲到晴，午後有雨。".into()
        })
    );
}

/// 2026/11/13 5 時版的原樣（只截短）：天氣概況寫成「今(13)日…明(14)日…」。
const W01_20261113: &str = r#"var W01_TIME=["中央氣象署氣象報告","115年11月13日5時發布","11月13日2時天氣概況："];
var W01_Content=[
  "高氣壓1026百帕，在北緯33度，東經127度，即在韓國南方海面，中心近似滯留。",
  "今(13)日臺灣各地及澎湖、金門、馬祖大多為多雲到晴，僅基隆北海岸有零星短暫雨。明(14)日東部有零星短暫雨，其他地區為多雲。",
  "海上濃霧描述：今(13)日花鳥山海面及浙江海面有局部霧，請注意。",
  "海上強風特報：<br />1、今(13日)下午起臺灣北部海面平均風力將增強至6級。"
];
"#;

#[test]
fn the_today_bracket_wording_is_the_outlook_too() {
    let o = parse_outlook(W01_20261113).unwrap();
    assert_eq!(o.date, "2026-11-13");
    assert!(o.body.starts_with("今(13)日臺灣各地"), "{}", o.body);
    // 全形括號、「今(13日)」也算。
    for head in ["今（13）日臺灣各地多雲", "今(13日)臺灣各地多雲"] {
        let js = format!("var W01_TIME=['115年11月13日5時發布']; var W01_Content=['高氣壓','{head}','海上濃霧描述：今(13)日有霧'];");
        assert_eq!(parse_outlook(&js).unwrap().body, head);
    }
}

#[test]
fn other_days_and_tomorrow_only_paragraphs_are_not_taken() {
    // 日期對不上發布日：不收。
    let js = "var W01_TIME=['115年11月13日5時發布']; var W01_Content=['今(12)日臺灣各地多雲'];";
    assert!(parse_outlook(js).unwrap_err().contains("0 則"));
    // 晚上版只講明天：不收（早上用不到）。
    let js = "var W01_TIME=['115年6月18日17時發布']; var W01_Content=['明(19)日臺灣各地及澎湖多雲'];";
    assert!(parse_outlook(js).unwrap_err().contains("0 則"));
    // 颱風時開頭沒有「今」：不收，留給人工。
    let js = "var W01_TIME=['115年6月26日11時發布']; var W01_Content=['第7號颱風北上，鋒面接近'];";
    assert!(parse_outlook(js).unwrap_err().contains("0 則"));
}

#[test]
fn missing_or_ambiguous_outlook_fails_closed() {
    let js = "var W01_TIME=['115年9月21日5時發布']; var W01_Content=['今、明甲','今、明乙'];";
    assert!(parse_outlook(js).unwrap_err().contains("2 則"));
}

#[test]
fn actual_rundown_shape_is_manual_and_gets_the_outlook_body() {
    let text = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n修改時間: 2026/9/21 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[主播_淑麗]\n[BAR]\nT2吹東北風! 秋高氣爽水氣少\n>]\n";
    let mut outcome = news_script_core::process_text("weather.txt", text, &Default::default());
    let Outcome::NeedsManualContent(ref mut entry) = outcome else {
        panic!("{outcome:?}")
    };
    let fetched = Ok(Outlook {
        date: "2026-09-21".into(),
        body: "今、明兩天多雲到晴。".into(),
    });
    apply_outlook(entry, &fetched, "2026-09-21");
    assert_eq!(entry.body, "今、明兩天多雲到晴。");
    assert!(entry.warnings.iter().any(|w| w.contains("天氣概況補入內文")));
    assert!(!entry.warnings.iter().any(|w| w.contains("無稿頭內文")));
}

#[test]
fn old_rundown_does_not_receive_todays_weather() {
    let text = "新聞名稱(標題): 代班報氣象0822\n樣式: LIVE\n修改時間: 2026/9/20 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成標題\n>]\n";
    let mut outcome = news_script_core::process_text("weather.txt", text, &Default::default());
    let Outcome::NeedsManualContent(ref mut entry) = outcome else {
        panic!("{outcome:?}")
    };
    apply_outlook(
        entry,
        &Ok(Outlook {
            date: "2026-09-21".into(),
            body: "今、明兩天多雲到晴。".into(),
        }),
        "2026-09-21",
    );
    assert!(entry.body.is_empty());
    assert!(entry
        .warnings
        .iter()
        .any(|w| w.contains("日期") && w.contains("不同")));
}

#[test]
fn yesterday_site_content_is_not_used_even_if_the_file_is_yesterday_too() {
    let text = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n修改時間: 2026/9/20 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成標題\n>]\n";
    let mut outcome = news_script_core::process_text("weather.txt", text, &Default::default());
    let Outcome::NeedsManualContent(ref mut entry) = outcome else {
        panic!("{outcome:?}")
    };
    apply_outlook(
        entry,
        &Ok(Outlook {
            date: "2026-09-20".into(),
            body: "今、明兩天多雲到晴。".into(),
        }),
        "2026-09-21",
    );
    assert!(entry.body.is_empty());
    assert!(entry.warnings.iter().any(|w| w.contains("不是台灣今天")));
}

#[test]
fn first_rank_wins_and_equal_rank_is_ambiguous() {
    let make = |slug: &str| {
        let text = format!(
            "新聞名稱(標題): {slug}\n樣式: LIVE\n\
            _______________________________________________________________\n\
            [<\n[BAR]\nT2合成標題\n>]\n"
        );
        news_script_core::process_text("weather.txt", &text, &Default::default())
    };
    let entries = vec![make("代班報氣象0822"), make("淑麗報氣象0822")];
    assert_eq!(select_targets(&entries), vec![Ok(1)]);
    assert_eq!(select_targets(&[make("代班報氣象0822")]), vec![Ok(0)]);
    assert_eq!(
        select_targets(&[make("淑麗報氣象0822"), make("淑麗報氣象0822")]),
        vec![Err(vec![0, 1])]
    );
    // v0.3.32：0722 和 0822 同一批各補各的，不算同順位。
    let both = vec![make("淑麗報氣象0722"), make("淑麗報氣象0822"), make("代班報氣象0722")];
    assert_eq!(select_targets(&both), vec![Ok(0), Ok(1)]);
}

#[test]
fn weather_with_body_or_without_title_is_not_overwritten_and_stays_for_review() {
    let outlook = Ok(Outlook {
        date: "2026-09-21".into(),
        body: "今、明兩天氣象署概況。".into(),
    });
    let cfg = news_script_core::config::Config::default();

    // 1. 有內文但沒標題（T2 空白）：不選進補稿、不覆蓋原內文、留在人工審查。
    let with_body_no_title = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n修改時間: 2026/9/21 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2   \n>]\n主播手寫氣象內文。\n";
    let mut s1 = news_script_core::import_files(&[("w1.txt".into(), with_body_no_title.into())], &cfg);
    assert!(select_targets(&s1.needs_manual).is_empty(), "已有內文且無標題不應選為補稿對象");
    if let Outcome::NeedsManualContent(entry) = &mut s1.needs_manual[0] {
        apply_outlook(entry, &outlook, "2026-09-21");
        assert_eq!(entry.body, "主播手寫氣象內文。", "有內文不可被氣象署概況覆蓋");
    }
    news_script_core::pass_weather_without_body(&mut s1);
    assert_eq!((s1.passed.len(), s1.needs_manual.len()), (0, 1));

    // 2. 沒標題也沒內文：不選進補稿、留在人工審查。
    let no_title_no_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n修改時間: 2026/9/21 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[主播_淑麗]\n>]\n";
    let mut s2 = news_script_core::import_files(&[("w2.txt".into(), no_title_no_body.into())], &cfg);
    assert!(select_targets(&s2.needs_manual).is_empty(), "沒標題不應選為補稿對象");
    news_script_core::pass_weather_without_body(&mut s2);
    assert_eq!((s2.passed.len(), s2.needs_manual.len()), (0, 1));

    // 3. 有標題沒內文：補入氣象署內文並移入通過（自動寫入）。
    let title_no_body = "新聞名稱(標題): 淑麗報氣象0822\n樣式: LIVE\n修改時間: 2026/9/21 08:10:31\n\
        _______________________________________________________________\n\
        [<\n[BAR]\nT2合成氣象標題\n>]\n";
    let mut s3 = news_script_core::import_files(&[("w3.txt".into(), title_no_body.into())], &cfg);
    assert_eq!(select_targets(&s3.needs_manual), vec![Ok(0)]);
    if let Outcome::NeedsManualContent(entry) = &mut s3.needs_manual[0] {
        apply_outlook(entry, &outlook, "2026-09-21");
    }
    news_script_core::pass_weather_without_body(&mut s3);
    assert_eq!((s3.passed.len(), s3.needs_manual.len()), (1, 0));
    assert_eq!(s3.passed[0].body, "今、明兩天氣象署概況。");
}
