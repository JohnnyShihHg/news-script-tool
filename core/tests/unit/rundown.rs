use super::*;
use crate::inews::{parse_list_line, parse_nsml};

/// 合成稿件字卡樣本。
const SAMPLE: &str = "[雙框_記者右]\nT1合成主播甲\nT2合成記者乙\n\n[SUPER右]\nT1推播 合成記者乙\n\n[BAR_最新大]\nT2合成醫師轉職\"月薪開價爭議\" 引發議論!\n\n[BAR_最新]\nT2合成院所薪資\"滿一年改抽成制\" 引熱議";

fn lines(text: &str) -> Vec<String> {
    text.lines().map(String::from).collect()
}

#[test]
fn the_sample_cards_give_bars_credit_and_dual() {
    let info = parse_script(&lines(SAMPLE));
    assert_eq!(
        info.bars,
        ["合成醫師轉職\"月薪開價爭議\" 引發議論!", "合成院所薪資\"滿一年改抽成制\" 引熱議"]
    );
    // 推播跟記者一樣算署名。
    assert_eq!(info.credit, "推播 合成記者乙");
    assert!(info.dual);
    assert_eq!(info.location, "");
}

#[test]
fn cues_and_tags_ignore_case_and_only_bar_cards_give_bars() {
    let text = "[bar_最新大]\nt2小寫標題\n\n[BAR]\nT2小寫標題\n\n[BAR_獨大]\nT2 獨家標題 \n\n[其他]\nT2不是標題\n\n[SUPER右]\nT1推播記者 合成記者丙";
    let info = parse_script(&lines(text));
    assert_eq!(info.bars, ["小寫標題", "獨家標題"], "deduped, in order, T2 under other cues ignored");
    assert_eq!(info.credit, "推播記者 合成記者丙");
    assert!(!info.dual);
}

#[test]
fn a_super_card_without_a_reporter_is_not_a_credit() {
    let text = "[SUPER右]\nT1現場畫面\n\n[SUPER大]\nT1記者 王小明\n\n[SUPER左]\nT1推播 不是右大";
    assert_eq!(parse_script(&lines(text)).credit, "記者 王小明");
    assert_eq!(parse_script(&lines("[SUPER右]\nT1現場畫面")).credit, "");
    assert_eq!(parse_script(&lines("[SUPER左]\nT1記者 王小明")).credit, "");
}

#[test]
fn the_location_is_the_trimmed_t1_after_the_cue() {
    let info = parse_script(&lines("[地點]\nT1  台北市信義區 \nT2不要\n\n[BAR]\nT2標題"));
    assert_eq!(info.location, "台北市信義區");
    assert_eq!(info.bars, ["標題"]);
    assert_eq!(parse_script(&lines("[地點_大]\nT1宜蘭")).location, "宜蘭");
}

#[test]
fn a_card_ends_at_the_blank_line_the_next_cue_or_the_block_close() {
    // [BAR] 後面沒有 T2、直接接下一張：不能把下一張的 T2 算進來。
    let info = parse_script(&lines("[<\n[BAR]\n[SUPER右]\nT2不是標題\n>]\nT2區塊外"));
    assert!(info.bars.is_empty(), "{:?}", info.bars);
    // [BAR] 後即使空一行再接下一張，也不能偷抓下一張的 T2。
    let info2 = parse_script(&lines("[<\n[BAR_大]\n\n[SUPER右]\nT2不是標題\n>]"));
    assert!(info2.bars.is_empty(), "{:?}", info2.bars);
    // 但 [BAR_大] 與自己的 T2 之間多空一行（真實專題稿常見）必須抓得到。
    let info3 = parse_script(&lines("[<\n[BAR_大]\n\nT2餐飲集團版圖擴張 立足台灣 進軍海外\n\nT2下段不要\n>]"));
    assert_eq!(info3.bars, ["餐飲集團版圖擴張 立足台灣 進軍海外"]);
}

#[test]
fn a_script_without_cards_is_empty() {
    assert_eq!(parse_script::<String>(&[]), ScriptInfo::default());
    assert_eq!(parse_script(&lines("今天天氣很好。")), ScriptInfo::default());
}

#[test]
fn timestamps_are_taipei_local_time() {
    assert_eq!(format_stamp("1775436877"), "2026-04-06 08:54:37");
    assert_eq!(format_stamp("1767196800"), "2026-01-01 00:00:00");
    assert_eq!(format_stamp(""), "");
    assert_eq!(format_stamp("abc"), "");
}

fn nsml(page: &str, title: &str, style: &str, tape: &str, modified: &str, script: &str) -> NsmlStory {
    let aps: String = script.lines().map(|l| format!("<ap>{l}</ap>")).collect();
    parse_nsml(&format!(
        "<nsml><fields><string id=\"page-number\">{page}</string><string id=\"title\">{title}</string>\
         <string id=\"v-style\">{style}</string><duration id=\"tape-time\">{tape}</duration>\
         <date id=\"modify-date\">{modified}</date></fields>\
         <body><p><a idref=\"0\"/></p><p>內文。</p></body><aeset><ae id=\"0\">{aps}</ae></aeset></nsml>"
    ))
}

fn entry() -> ListEntry {
    parse_list_line("-f-------- 1 1     0 Oct 25 06:19  0000ABCD:00001234:00005678 訊息框").unwrap()
}

#[test]
fn a_rundown_row_becomes_a_story_record() {
    let story = nsml("A5", "推播合成記者醫療", "LIVE", "45", "1793499135", SAMPLE);
    let r = story_record(&entry(), &story).unwrap();
    assert_eq!((r.slug.as_str(), r.id.as_str(), r.style.as_str()), ("推播合成記者醫療", "0000ABCD:00001234", "LIVE"));
    assert_eq!(r.tape_seconds, 45);
    assert_eq!(r.bars.len(), 2);
    assert_eq!(r.credit, "推播 合成記者乙");
    assert!(r.dual);
    assert_eq!(r.updated, "2026-11-01 10:12:15");
    // 帶長空白或不是數字：0。
    assert_eq!(story_record(&entry(), &nsml("A5", "x", "", "", "", "")).unwrap().tape_seconds, 0);
    assert_eq!(story_record(&entry(), &nsml("A5", "x", "", "1:05", "", "")).unwrap().tape_seconds, 0);
}

#[test]
fn commercials_dividers_and_rows_without_a_slug_are_not_stories() {
    assert!(story_record(&entry(), &nsml("=========", "=CM 3==", "", "", "", "")).is_none());
    assert!(story_record(&entry(), &nsml(" =CM", "廣告", "", "", "", "")).is_none());
    assert!(story_record(&entry(), &nsml("A1", "  ", "SOT", "", "", "")).is_none());
    // 沒有序號、沒有樣式的列（大片頭）照留。
    assert!(story_record(&entry(), &nsml("", "大片頭", "", "", "", "")).is_some());
}

fn rec(slug: &str, updated: &str) -> RundownStory {
    RundownStory { slug: slug.into(), updated: updated.into(), ..Default::default() }
}

#[test]
fn merging_overwrites_by_slug_keeps_unseen_stories_and_counts_changes() {
    let mut day = RundownDay::new("2026-11-01");
    day.merge("1000", vec![rec("甲", "a"), rec("乙", "a"), rec("甲", "b")]);
    let versions = |d: &RundownDay| d.shows["1000"].iter().map(|s| (s.slug.clone(), s.version, s.updated.clone())).collect::<Vec<_>>();
    // 同一輪重複的 slug 只留後面那份，也不算「變過」。
    assert_eq!(versions(&day), [("甲".into(), 1, "b".into()), ("乙".into(), 1, "a".into())]);
    // 一模一樣的下一輪：版本不動。
    day.merge("1000", vec![rec("甲", "b"), rec("乙", "a")]);
    assert_eq!(versions(&day)[0].1, 1);
    // 乙改了、甲這輪被抽掉、丙是新的。
    day.merge("1000", vec![rec("乙", "c"), rec("丙", "c")]);
    assert_eq!(
        versions(&day),
        [("甲".into(), 1, "b".into()), ("乙".into(), 2, "c".into()), ("丙".into(), 1, "c".into())]
    );
    // 別的節次同 slug 是另一則。
    day.merge("1100", vec![rec("甲", "z")]);
    assert_eq!(day.shows["1100"][0].version, 1);
}

#[test]
fn the_json_has_the_agreed_shape_and_round_trips() {
    let mut day = RundownDay::new("2026-11-01");
    let story = nsml("A5", "推播合成記者醫療", "LIVE", "0", "1793499135", SAMPLE);
    day.merge("1000", vec![story_record(&entry(), &story).unwrap()]);
    let json = day.to_json();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["date"], "2026-11-01");
    let s = &v["shows"]["1000"][0];
    assert_eq!(s["slug"], "推播合成記者醫療");
    assert_eq!(s["id"], "0000ABCD:00001234");
    assert_eq!(s["style"], "LIVE");
    assert_eq!(s["tape_seconds"], 0);
    assert_eq!(s["bars"][1], "合成院所薪資\"滿一年改抽成制\" 引熱議");
    assert_eq!(s["credit"], "推播 合成記者乙");
    assert_eq!(s["dual"], true);
    assert_eq!(s["location"], "");
    assert_eq!(s["version"], 1);
    assert_eq!(s["updated"], "2026-11-01 10:12:15");
    // 欄位順序照約定。
    let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(RundownDay::from_json(&json).unwrap(), day);
    assert!(json.find("\"slug\"").unwrap() < json.find("\"id\"").unwrap());
    assert!(json.find("\"location\"").unwrap() < json.find("\"version\"").unwrap());
    assert_eq!(keys.len(), 10);
}

#[test]
fn video_id_is_recorded_and_round_trips_when_present() {
    let story = parse_nsml(
        "<nsml><fields><string id=\"page-number\">*308</string><string id=\"title\">合成尾牙18SL</string>\
         <string id=\"v-style\"></string><string id=\"video-id\">20261220-308-X5</string>\
         <duration id=\"tape-time\">90</duration><date id=\"modify-date\">1793499135</date></fields>\
         <body><p><a idref=\"0\"/></p><p>內文。</p></body><aeset><ae id=\"0\"><ap>[BAR_最新大]</ap><ap>T2合成標題</ap></ae></aeset></nsml>",
    );
    let rec = story_record(&entry(), &story).unwrap();
    assert_eq!(rec.style, "");
    assert_eq!(rec.video_id, "20261220-308-X5");
    let mut day = RundownDay::new("2026-12-20");
    day.merge("1800", vec![rec]);
    let json = day.to_json();
    assert!(json.contains("\"video_id\": \"20261220-308-X5\""));
    assert_eq!(RundownDay::from_json(&json).unwrap(), day);
}
