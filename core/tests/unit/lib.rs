use super::*;

#[test]
fn a_panicking_parse_becomes_a_named_parse_failure() {
    // Silence the default hook: this panic is the thing under test, and its
    // backtrace in the test output would just look like a failure.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = isolate("合成爆炸稿件.txt", || panic!("byte index 2 is not a char boundary"));
    std::panic::set_hook(previous);

    match outcome {
        Outcome::ParseFailed { file_name, reason, .. } => {
            assert_eq!(file_name, "合成爆炸稿件.txt");
            // The reason has to carry the cause, or the next crash is just as hard
            // to trace back to a script as this one was.
            assert!(reason.contains("char boundary"), "reason was {reason:?}");
        }
        other => panic!("expected ParseFailed, got {other:?}"),
    }
}
