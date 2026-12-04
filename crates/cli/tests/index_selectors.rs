mod support;
use support::{APP, TestEnv};

#[test]
fn indexed_text_selects_the_requested_row_and_zero_is_rejected() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-list"]).ok();
    let first = env.cli(&["get", "text", "nth=2 text=Row"]).ok().stdout;
    assert_eq!(first.trim(), "Row 2");
    assert_eq!(env.cli(&["get", "text", "text=Row#2"]).ok().stdout, first);
    assert_eq!(
        env.cli(&["--json", "get", "text", "text=Row#0"])
            .failed()
            .json()["code"],
        "invalid_argument"
    );
    let clicked = env.cli(&["click", "nth=2 text=Row"]).ok();
    assert!(clicked.stdout.contains("Row 2"));
    assert_eq!(
        env.cli(&["get", "text", "#detail-2"]).ok().stdout.trim(),
        "Detail 2"
    );
}
