mod support;
use support::{APP, TestEnv};

#[test]
fn transient_expectation_is_observed_before_follow_up_settling_and_requires_new_text() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let existing = env
        .cli(&[
            "--json",
            "click",
            "#tab-list",
            "--expect-transient",
            "Username",
        ])
        .failed()
        .json();
    assert_eq!(existing["code"], "invalid_argument");
    let appeared = env
        .cli(&[
            "--json",
            "click",
            "#tab-list",
            "--expect-transient",
            "Row 1",
        ])
        .ok()
        .json();
    assert_eq!(appeared["data"]["transientVerified"], true);
    let missing = env
        .cli(&[
            "--json",
            "click",
            "#tab-login",
            "--expect-transient",
            "never appears",
        ])
        .failed()
        .json();
    assert_eq!(missing["code"], "expectation_failed");
    assert_eq!(missing["data"]["accepted"], true);
}
