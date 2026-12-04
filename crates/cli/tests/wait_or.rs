mod support;
use support::{APP, TestEnv};

#[test]
fn repeated_text_flags_wait_for_success_or_error_without_sequential_timeouts() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let reply = env
        .cli(&[
            "--json",
            "wait",
            "--text",
            "not shown",
            "--text",
            "Username",
            "--timeout",
            "50",
        ])
        .ok()
        .json();
    assert_eq!(reply["data"]["element"]["name"], "Username");
    let missing = env
        .cli(&[
            "--json",
            "wait",
            "--text",
            "none-a",
            "--text",
            "none-b",
            "--timeout",
            "1",
        ])
        .failed()
        .json();
    assert_eq!(missing["code"], "wait_timeout");
    assert_eq!(
        env.cli(&["--json", "wait", "--text", "a", "--text", "b", "--gone"])
            .failed()
            .json()["code"],
        "invalid_argument"
    );
}
