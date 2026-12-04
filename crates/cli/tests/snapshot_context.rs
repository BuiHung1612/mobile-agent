mod support;
use support::{APP, TestEnv};

#[test]
fn every_snapshot_warns_when_a_system_dialog_covers_the_page_including_deltas() {
    let env = TestEnv::start("ios");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-system"]).ok();
    env.cli(&["click", "#system-permission"]).ok();
    for args in [
        vec!["--json", "snapshot", "-i", "--hints"],
        vec!["--json", "snapshot", "--delta"],
        vec!["--json", "snapshot", "--since", "last"],
    ] {
        let reply = env.cli(&args).ok().json();
        assert!(
            reply["warning"]
                .as_str()
                .unwrap_or_default()
                .contains("covers the page"),
            "{reply}"
        );
    }
}
