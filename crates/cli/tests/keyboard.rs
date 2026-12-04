mod support;
use support::{APP, TestEnv};

#[test]
fn keyboard_status_and_hide_do_not_submit_the_focused_form() {
    for platform in ["android", "ios"] {
        let env = TestEnv::start(platform);
        env.cli(&["open", APP]).ok();
        assert_eq!(
            env.cli(&["keyboard", "status"]).ok().stdout.trim(),
            "hidden"
        );
        env.cli(&["click", "#login-username"]).ok();
        assert_eq!(
            env.cli(&["keyboard", "status"]).ok().stdout.trim(),
            "visible"
        );
        env.cli(&["keyboard", "hide"]).ok();
        assert_eq!(
            env.cli(&["keyboard", "status"]).ok().stdout.trim(),
            "hidden"
        );
        assert!(
            env.cli(&["snapshot", "-i"])
                .ok()
                .stdout
                .contains("login-submit")
        );
        env.cli(&["keyboard", "dismiss"]).ok();
    }
}
