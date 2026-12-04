mod support;
use support::{APP, TestEnv};

#[test]
fn alert_actions_require_a_system_dialog_and_an_explicit_label() {
    let env = TestEnv::start("ios");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-system"]).ok();
    let absent = env
        .cli(&["--json", "alert", "accept", "Allow"])
        .failed()
        .json();
    assert_eq!(absent["code"], "no_system_alert");
    env.cli(&["click", "#system-permission"]).ok();
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    assert!(listing.contains("Allow"), "{listing}");
    env.cli(&["alert", "accept", "Allow While Using App"]).ok();
    assert!(
        !env.cli(&["snapshot", "-i"])
            .ok()
            .stdout
            .contains("Don’t Allow")
    );
    assert_eq!(
        env.cli(&["--json", "alert", "dismiss", "Allow"])
            .failed()
            .json()["code"],
        "no_system_alert"
    );
}
