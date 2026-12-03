//! An action answers with the screen's delta once it settled, so that an
//! agent needs no `wait --settle` and `snapshot -i` after it.

mod support;

use support::{Run, TestEnv, ref_of};

/// The other tests run with the delta off, to read an action's line alone.
fn click(env: &TestEnv, args: &[&str]) -> Run {
    let mut line = vec!["click"];
    line.extend(args);
    env.cli_env(&line, &[("MOBILE_AGENT_NO_DELTA", "0")])
}

#[test]
fn a_click_answers_with_the_listing_it_led_to() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let run = click(&env, &[&fixture]).ok();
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
    click(&env, &[&fixture]).ok();
    click(&env, &["#tab-list"]).ok();
    let run = click(&env, &["#tab-list"]).ok();
    assert!(
        run.stdout.contains("unchanged (revision") || run.stdout.contains("delta (revision"),
        "the reply is a delta against the one before: {}",
        run.stdout
    );
    assert!(run.stdout.lines().count() < 6, "{}", run.stdout);
}

#[test]
fn no_delta_leaves_the_action_alone() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let run = click(&env, &[&fixture, "--no-delta"]).ok();
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
}

#[test]
fn the_json_reply_carries_the_delta_under_after() {
    let env = TestEnv::start("android");
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    let reply = click(&env, &["--json", &fixture]).ok().json();
    assert!(
        reply["data"]["after"]["snapshot"].is_object(),
        "{}",
        reply["data"]
    );
    let alone = click(&env, &["--json", "#tab-list", "--no-delta"])
        .ok()
        .json();
    assert!(alone["data"].get("after").is_none(), "{}", alone["data"]);
}

#[test]
fn a_failed_action_has_no_delta() {
    let env = TestEnv::start("android");
    let run = click(&env, &["--json", "#nothing-here", "--timeout", "300"]).failed();
    assert!(run.json()["data"].get("after").is_none());
}

/// Opens the fixture's login screen and logs in, so that "Signed out"
/// leaves the screen and "Welcome, agent" comes.
fn log_in(env: &TestEnv) {
    env.cli(&["open", support::APP]).ok();
    env.cli(&["fill", "#login-username", "agent"]).ok();
    env.cli(&["fill", "#login-password", "hunter2"]).ok();
}

fn wait(env: &TestEnv, args: &[&str]) -> Run {
    let mut line = vec!["wait"];
    line.extend(args);
    env.cli_env(&line, &[("MOBILE_AGENT_NO_DELTA", "0")])
}

#[test]
fn a_text_wait_that_finds_its_text_lists_the_screen_with_refs() {
    let env = TestEnv::start("android");
    log_in(&env);
    env.cli(&["click", "#login-submit"]).ok();
    let run = wait(&env, &["--text", "Welcome, agent"]).ok();
    assert!(run.stdout.starts_with("✓ Found"), "{}", run.stdout);
    assert!(
        run.stdout.contains("[id=login-submit, ref=e"),
        "the whole screen follows, with refs to act on: {}",
        run.stdout
    );
    let json = wait(&env, &["--json", "--text", "Welcome, agent"])
        .ok()
        .json();
    assert!(
        json["data"]["after"]["snapshot"].is_string(),
        "{}",
        json["data"]
    );
}

#[test]
fn a_wait_with_no_delta_answers_with_its_line_alone() {
    let env = TestEnv::start("android");
    log_in(&env);
    env.cli(&["click", "#login-submit"]).ok();
    let run = wait(&env, &["--text", "Welcome, agent", "--no-delta"]).ok();
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
}

#[test]
fn a_text_wait_for_what_is_gone_ends_once_no_element_shows_it() {
    let env = TestEnv::start("android");
    log_in(&env);
    let slow = wait(
        &env,
        &["--text", "Signed out", "--gone", "--timeout", "300"],
    )
    .failed();
    assert!(slow.stderr.contains("Signed out"), "{}", slow.stderr);
    env.cli(&["click", "#login-submit"]).ok();
    let run = wait(&env, &["--text", "Signed out", "--gone"]).ok();
    assert!(run.stdout.contains("[id="), "{}", run.stdout);
}

#[test]
fn a_failed_wait_lists_nothing() {
    let env = TestEnv::start("android");
    log_in(&env);
    let run = wait(
        &env,
        &["--text", "Never shown", "--timeout", "200", "--json"],
    )
    .failed();
    assert!(run.json()["data"].get("after").is_none());
}

/// The reply's `after` for a click, as JSON.
fn after_of(env: &TestEnv, target: &str) -> serde_json::Value {
    click(env, &["--json", target]).ok().json()["data"]["after"].clone()
}

#[test]
fn a_click_that_changes_the_screen_settles_again_and_reads_it_whole() {
    let env = TestEnv::start("android");
    log_in(&env);
    env.cli(&["press", "Back"]).ok();
    let after = after_of(&env, "#tab-list");
    assert_eq!(after["settledAgain"], true, "{after}");
    assert_eq!(after["snapshot"]["kind"], "full", "{after}");
    assert!(
        after["snapshot"]["tree"]
            .as_str()
            .is_some_and(|tree| tree.contains("Row 1")),
        "{after}"
    );
}

#[test]
fn a_click_that_changes_little_is_not_read_again() {
    let env = TestEnv::start("android");
    log_in(&env);
    env.cli(&["press", "Back"]).ok();
    after_of(&env, "#tab-list");
    let after = after_of(&env, "#tab-list");
    assert!(after.get("settledAgain").is_none(), "{after}");
}

#[test]
fn a_scroll_is_never_read_again() {
    let env = TestEnv::start("android");
    log_in(&env);
    env.cli(&["press", "Back"]).ok();
    click(&env, &["#tab-list"]).ok();
    let run = env.cli_env(
        &["--json", "scroll", "down", "400"],
        &[("MOBILE_AGENT_NO_DELTA", "0")],
    );
    let after = run.ok().json()["data"]["after"].clone();
    assert!(after.get("settledAgain").is_none(), "{after}");
}
