use super::*;

#[test]
fn a_url_in_an_error_message_never_carries_the_key() {
    // reqwest 的錯誤訊息長這樣（實測過）。金鑰已經改走標頭，但萬一哪天又回到
    // 網址上，這層遮蔽要接得住。
    let msg = "error sending request for url (https://generativelanguage.googleapis.com/v1beta/models/x:generateContent?key=AIzaSyABCDEF1234567890)";
    let out = redact_key(msg);
    assert!(!out.contains("AIzaSyABCDEF1234567890"), "金鑰漏出來了：{out}");
    assert!(out.contains("key=***"));
    // 其餘內容要留著，不然錯誤訊息就沒用了
    assert!(out.contains("generativelanguage.googleapis.com"));
}

#[test]
fn redaction_is_case_insensitive_and_handles_several_occurrences() {
    let out = redact_key("a KEY=AIzaAAAA1111 b key=BBBB2222 c");
    assert_eq!(out, "a KEY=*** b key=*** c");
}

#[test]
fn a_message_without_a_key_is_untouched() {
    let msg = "連線逾時：dns error";
    assert_eq!(redact_key(msg), msg);
}
