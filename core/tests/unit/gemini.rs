use super::*;

#[test]
fn keyword_prompt_tells_the_model_to_avoid_bare_numbers() {
    // Regression guard for real output like #1萬1千元 / #4分鐘 / #230支 -- the
    // model was technically obeying "do not fabricate" by picking any literal
    // figure from the body, which produces hashtags with no search value. The
    // prompt needs an explicit steer toward named entities/event type and away
    // from amounts/counts/timestamps, not just a wider "do not fabricate" rule.
    let prompt = keyword_prompt("標題", "內文", 4);
    assert!(prompt.contains("避免選"), "prompt lost its guidance against low-signal numeric keywords");
    assert!(prompt.contains("金額") && prompt.contains("時間點"), "prompt should name the exact failure mode seen in production");
    assert!(prompt.contains("人名") && prompt.contains("地名"), "prompt should steer toward named entities instead");
}

#[test]
fn keyword_prompt_forbids_reporter_names() {
    let prompt = keyword_prompt("標題", "內文", 4);
    assert!(prompt.contains("連線記者") && prompt.contains("不可當關鍵字"));
}

fn tags(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| format!("#{w}")).collect()
}

#[test]
fn reporter_names_are_dropped_and_spares_fill_the_gap() {
    let body = "現場由連線記者王小明為您報導。另外記者 陳美報導指出，台中市長林大同表示將加強巡邏。";
    let words = tags(&["王小明", "台中", "陳美", "林大同", "巡邏", "治安"]);
    assert_eq!(drop_reporter_names(words, body, 4), tags(&["台中", "林大同", "巡邏", "治安"]));
}

#[test]
fn press_conference_is_not_a_byline() {
    let body = "記者會上，王大明宣布參選。";
    let words = tags(&["王大明", "記者會", "參選", "會上"]);
    // 記者會 itself is dropped by the 記者 rule; the person in the news stays.
    assert_eq!(drop_reporter_names(words, body, 4), tags(&["王大明", "參選", "會上"]));
}

#[test]
fn keywords_are_capped_at_count_without_reporters() {
    let words = tags(&["甲地", "乙案", "丙人", "丁事", "戊物", "己處"]);
    assert_eq!(drop_reporter_names(words, "沒有記者署名", 4).len(), 4);
}

#[test]
fn rate_limit_error_tells_the_user_to_wait_rather_than_dumping_the_status() {
    let err = GeminiError::Api { status: 429, body: "{\"error\":\"RESOURCE_EXHAUSTED\"}".into() };
    assert!(err.is_rate_limited());
    let msg = err.to_string();
    assert!(msg.contains("一分鐘"), "expected actionable wait hint, got: {msg}");
    assert!(!msg.contains("RESOURCE_EXHAUSTED"), "raw body should not leak: {msg}");
}

#[test]
fn non_429_api_errors_are_not_treated_as_rate_limiting() {
    let err = GeminiError::Api { status: 404, body: "model not found".into() };
    assert!(!err.is_rate_limited());
    assert!(err.to_string().contains("404"));
}

#[test]
fn parses_plain_json_array() {
    let words = parse_keywords_json(r#"["合成甲", "合成乙", "合成丙", "合成丁"]"#).unwrap();
    assert_eq!(words, vec!["#合成甲", "#合成乙", "#合成丙", "#合成丁"]);
}

#[test]
fn strips_hash_prefix_if_model_already_added_one() {
    let words = parse_keywords_json(r##"["#AI", "2026"]"##).unwrap();
    assert_eq!(words, vec!["#AI", "#2026"]);
}

#[test]
fn strips_markdown_fence_if_model_ignores_the_instruction() {
    let words = parse_keywords_json("```json\n[\"甲\", \"乙\"]\n```").unwrap();
    assert_eq!(words, vec!["#甲", "#乙"]);
}

#[test]
fn empty_array_is_an_error_not_a_silent_empty_result() {
    assert!(parse_keywords_json("[]").is_err());
}

#[test]
fn group_prompt_sends_the_whole_group_and_asks_for_count_in_total() {
    let titles = vec!["合成甲標題".to_string(), "合成乙標題".to_string()];
    let prompt = group_keyword_prompt("合成甲標題  2026/10/17【合成晚報】", &titles, 4);
    assert!(prompt.contains("合成甲標題\n合成乙標題"));
    assert!(prompt.contains("共 2 則") && prompt.contains("這整組清單產生正好 4 個"));
    assert!(prompt.contains("【合成晚報】"));
}

#[test]
fn malformed_json_is_a_parse_error() {
    assert!(parse_keywords_json("not json").is_err());
}
