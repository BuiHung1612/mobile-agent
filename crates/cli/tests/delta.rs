//! An action answers with the screen's delta once it settled, so that an
//! agent needs no `wait --settle` and `snapshot -i` after it.

mod support;

use support::{TestEnv, ref_of};

#[test]
fn a_click_answers_with_the_listing_it_led_to() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let run = env.cli(&["click", &fixture]).ok();
    assert!(run.stdout.starts_with("✓ Done"), "{}", run.stdout);
    assert!(
        run.stdout.lines().count() > 1,
        "the delta follows the click's line: {}",
        run.stdout
    );
    assert!(run.stdout.contains("[id="), "{}", run.stdout);
}

#[test]
fn a_second_action_answers_with_only_what_changed() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    env.cli(&["click", &fixture]).ok();
    let run = env.cli(&["click", "#tab-list"]).ok();
    assert!(
        run.stdout.contains("delta (revision"),
        "the reply is a delta against the first: {}",
        run.stdout
    );
}

#[test]
fn no_delta_leaves_the_action_alone() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let run = env.cli(&["click", &fixture, "--no-delta"]).ok();
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
}

#[test]
fn the_json_reply_carries_the_delta_under_after() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let reply = env.cli(&["--json", "click", &fixture]).ok().json();
    assert!(
        reply["data"]["after"]["snapshot"].is_object(),
        "{}",
        reply["data"]
    );
    let alone = env
        .cli(&["--json", "click", "#tab-list", "--no-delta"])
        .ok()
        .json();
    assert!(alone["data"].get("after").is_none(), "{}", alone["data"]);
}

#[test]
fn a_failed_action_has_no_delta() {
    let env = TestEnv::start("android");
    let run = env
        .cli(&["--json", "click", "#nothing-here", "--timeout", "300"])
        .failed();
    assert!(run.json()["data"].get("after").is_none());
}
