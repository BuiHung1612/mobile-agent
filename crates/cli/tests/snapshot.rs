//! Snapshot output (spec `agent-cli`: Command grammar, Output formats).

mod support;

use serde_json::Value;
use support::{APP, TestEnv, ends_with_ref};

#[test]
fn an_interactive_snapshot_lists_a_heading_and_two_buttons_each_ending_with_a_ref() {
    let env = TestEnv::start("android");
    let run = env.cli(&["snapshot", "-i"]).ok();
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{}", run.stdout);
    assert!(lines[0].starts_with("- heading \"Home\" ["), "{}", lines[0]);
    assert!(
        lines[1].starts_with("- button \"Fixture\" ["),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("- button \"Settings\" ["),
        "{}",
        lines[2]
    );
    for line in &lines {
        assert!(ends_with_ref(line), "{line} does not end with a ref");
    }
    assert_eq!(run.stderr, "");
}

#[test]
fn the_json_snapshot_follows_agent_browser_shape() {
    let env = TestEnv::start("android");
    let run = env.cli(&["--json", "snapshot", "-i"]).ok();
    assert_eq!(
        run.stdout.lines().count(),
        1,
        "one line of JSON: {}",
        run.stdout
    );
    assert!(
        run.stdout.starts_with("{\"success\":true,\"data\":{"),
        "the envelope keeps agent-browser's field order: {}",
        run.stdout
    );
    let reply = run.json();
    assert_eq!(reply["error"], Value::Null);
    assert!(reply.get("code").is_none());
    let data = &reply["data"];
    let listing = data["snapshot"].as_str().expect("the listing");
    assert!(listing.contains("- button \"Fixture\" [id=launcher-fixture, ref=e2]"));
    assert_eq!(data["refs"]["e1"]["role"], "heading");
    assert_eq!(data["refs"]["e1"]["name"], "Home");
    assert_eq!(data["refs"]["e3"]["name"], "Settings");
    assert_eq!(data["removedRefs"], serde_json::json!([]));
    assert_eq!(data["origin"], "com.android.launcher3");
    assert_eq!(data["target"], "emulator-5554");
    assert!(
        data["replicaRevision"].as_u64().is_some_and(|r| r > 0),
        "{reply}"
    );
    assert_eq!(data["verdict"]["degraded"], false);
    assert_eq!(data["verdict"]["backend"], "fake");
}

#[test]
fn removed_refs_name_the_refs_the_previous_snapshot_listed() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "-i"]).ok();
    env.cli(&["click", "@e2"]).ok();
    let reply = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    let removed: Vec<&str> = reply["data"]["removedRefs"]
        .as_array()
        .expect("removed refs")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(removed, ["@e1", "@e2", "@e3"], "{reply}");
}

#[test]
fn a_full_snapshot_also_lists_text_and_system_bars() {
    let env = TestEnv::start("android");
    let full = env.cli(&["snapshot"]).ok().stdout;
    assert!(full.contains("- heading \"Home\""), "{full}");
    assert!(
        full.contains("- text \"12:30\""),
        "the status bar is listed: {full}"
    );
    let interactive = env.cli(&["snapshot", "-i"]).ok().stdout;
    assert!(!interactive.contains("12:30"), "{interactive}");
}

#[test]
fn depth_limits_the_listing() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-list"]).ok();
    let full = env.cli(&["snapshot"]).ok().stdout;
    assert!(
        full.contains("\n  - button \"Row 1\""),
        "rows nest under the list: {full}"
    );
    let shallow = env.cli(&["snapshot", "-d", "0"]).ok().stdout;
    assert!(shallow.contains("- list [id=list"), "{shallow}");
    assert!(
        !shallow.contains("  - "),
        "nothing below depth 0: {shallow}"
    );
    assert!(shallow.lines().count() < full.lines().count());
    assert!(
        shallow.contains("deeper elements not listed: depth limit 0"),
        "a cut listing says so: {shallow}"
    );
    assert!(!full.contains("not listed"), "{full}");
}

#[test]
fn scope_lists_only_the_subtree_with_depths_from_it_and_keeps_refs() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-list"]).ok();
    let full = env.cli(&["snapshot"]).ok().stdout;
    let scoped = env.cli(&["snapshot", "--scope", "role=list"]).ok().stdout;
    assert!(scoped.starts_with("- list [id=list"), "{scoped}");
    assert!(
        scoped.contains("\n  - button \"Row 1\""),
        "depths count from the scope: {scoped}"
    );
    assert!(scoped.lines().count() < full.lines().count(), "{scoped}");
    let row = |listing: &str| {
        listing
            .lines()
            .find(|l| l.contains("button \"Row 1\""))
            .map(|l| l[l.find("ref=").unwrap()..].to_owned())
    };
    assert_eq!(row(&scoped), row(&full), "refs stay the same");
    assert!(
        !scoped.contains("12:30"),
        "the status bar is outside: {scoped}"
    );
    env.cli(&["snapshot", "--scope", "#nothing-here"]).failed();
}

#[test]
fn delta_snapshots_start_full_then_report_unchanged_and_changes() {
    let env = TestEnv::start("android");
    let first = env
        .cli(&["--json", "snapshot", "-i", "--delta"])
        .ok()
        .json();
    assert_eq!(first["data"]["snapshot"]["kind"], "full", "{first}");
    assert_eq!(first["data"]["snapshot"]["revision"], 1);
    assert!(
        first["data"]["snapshot"]["tree"]
            .as_str()
            .unwrap_or("")
            .contains("Fixture")
    );

    let same = env
        .cli(&["--json", "snapshot", "-i", "--delta"])
        .ok()
        .json();
    assert_eq!(same["data"]["snapshot"]["kind"], "unchanged", "{same}");
    assert_eq!(same["data"]["snapshot"]["baseRevision"], 1);
    assert_eq!(same["data"]["snapshot"]["revision"], 2);
    let human = env.cli(&["snapshot", "-i", "--delta"]).ok().stdout;
    assert_eq!(human.trim(), "unchanged (revision 3)");

    let forced = env
        .cli(&["--json", "snapshot", "-i", "--delta", "--full"])
        .ok()
        .json();
    assert_eq!(forced["data"]["snapshot"]["kind"], "full", "{forced}");
    assert_eq!(forced["data"]["snapshot"]["revision"], 4);
}

/// Design D5 of action-verdicts: a delta snapshot whose kind is `delta`
/// prints a header naming the lines of the last delta snapshot's listing
/// it replaces, then the lines that take their place as the listing prints
/// them, where it printed the delta object as JSON; `--json` keeps the
/// object.
#[test]
fn a_delta_snapshot_prints_the_lines_that_changed_under_a_header_naming_them() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let first = env.cli(&["snapshot", "-i", "--delta"]).ok().stdout;
    let line = first
        .lines()
        .position(|line| line.contains("id=login-username"))
        .unwrap_or_else(|| panic!("no username field in {first}"))
        + 1;
    env.cli(&["fill", "#login-username", "agent"]).ok();
    env.cli(&["press", "Back"]).ok();
    let run = env.cli(&["snapshot", "-i", "--delta"]).ok();
    let lines: Vec<&str> = run.stdout.lines().collect();
    let header = format!("delta (revision 2 from 1): line {line} replaced by");
    assert_eq!(lines.first(), Some(&header.as_str()), "{}", run.stdout);
    assert_eq!(lines.len(), 2, "{}", run.stdout);
    assert!(
        lines[1].starts_with("- textbox \"Username\" [") && lines[1].ends_with(": agent"),
        "{}",
        run.stdout
    );
    env.cli(&["fill", "#login-username", "agents"]).ok();
    env.cli(&["press", "Back"]).ok();
    let reply = env
        .cli(&["--json", "snapshot", "-i", "--delta"])
        .ok()
        .json();
    let delta = &reply["data"]["snapshot"];
    assert_eq!(delta["kind"], "delta", "{reply}");
    assert_eq!(delta["baseRevision"], 2, "{reply}");
    assert_eq!(delta["treeChange"]["startLine"], line - 1, "{reply}");
    assert_eq!(delta["treeChange"]["deleteCount"], 1, "{reply}");
}

#[test]
fn an_ios_target_lists_the_same_launcher() {
    let env = TestEnv::start("ios");
    let run = env.cli(&["snapshot", "-i"]).ok();
    assert_eq!(
        run.stdout,
        "- heading \"Home\" [id=launcher-title, ref=e1]\n- button \"Fixture\" [id=launcher-fixture, ref=e2]\n- button \"Settings\" [id=launcher-settings, ref=e3]\n"
    );
}

/// A snapshot's data says how long the daemon took to answer it and
/// whether the replica served it without reading the device.
#[test]
fn a_snapshot_says_how_long_the_daemon_took_and_whether_the_replica_served_it() {
    let env = TestEnv::start("android");
    let first = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    let data = &first["data"];
    assert_eq!(
        data["servedFromReplica"], false,
        "the first snapshot reads the device: {first}"
    );
    assert!(
        data["readMs"].as_f64().is_some_and(|ms| ms >= 0.0),
        "{first}"
    );
    let warm = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    assert_eq!(warm["data"]["servedFromReplica"], true, "{warm}");
    assert!(
        warm["data"]["readMs"]
            .as_f64()
            .is_some_and(|ms| (0.0..50.0).contains(&ms)),
        "{warm}"
    );
    let delta = env.cli(&["--json", "snapshot", "--delta"]).ok().json();
    assert_eq!(delta["data"]["servedFromReplica"], true, "{delta}");
    assert!(delta["data"]["readMs"].as_f64().is_some(), "{delta}");

    env.cli(&["open", APP]).ok();
    let after = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    assert!(after["data"]["servedFromReplica"].is_boolean(), "{after}");
}

/// A fake Simulator shows what the Simulator's reader reports: system UI
/// named by its process name, SpringBoard, on the home screen and over a
/// permission prompt, and an in-app alert in a modal window of its own
/// above the app's, which the mirror names `dialog "In-app alert"`.
#[test]
fn a_fake_simulator_names_springboard_and_puts_an_in_app_alert_in_a_modal_window() {
    let env = TestEnv::start("ios");
    let home = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    assert_eq!(home["data"]["origin"], "SpringBoard", "{home}");

    env.cli(&["open", "--env", "FIXTURE_INITIAL_TAB=system", APP])
        .ok();
    let system = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    let listing = system["data"]["snapshot"].as_str().unwrap_or_default();
    let permission = support::ref_of(listing, "system-permission");
    env.cli(&["click", "#system-alert"]).ok();
    let alert = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    assert_eq!(alert["data"]["origin"], APP, "{alert}");
    let shown = alert["data"]["snapshot"].as_str().unwrap_or_default();
    assert!(shown.contains("id=inapp-alert-ok"), "{shown}");
    assert!(!shown.contains("id=system-permission"), "{shown}");
    let covered = env.cli(&["--json", "click", &permission]).failed().json();
    assert_eq!(covered["code"], "element_covered", "{covered}");
    let message = covered["error"].as_str().unwrap_or_default();
    assert!(
        message.contains("dialog \"In-app alert\""),
        "the alert's own window covers the app: {message}"
    );
    env.cli(&["click", "#inapp-alert-ok"]).ok();

    env.cli(&["click", "#system-permission"]).ok();
    let prompt = env.cli(&["--json", "snapshot", "-i"]).ok().json();
    assert_eq!(prompt["data"]["origin"], "SpringBoard", "{prompt}");
}

#[test]
fn since_last_prints_the_unchanged_count_alone_when_the_screen_is_as_it_was() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "-i"]).ok();
    let run = env.cli(&["snapshot", "-i", "--since", "last"]).ok();
    assert_eq!(run.stdout, "unchanged: 3 elements\n");
}

#[test]
fn since_last_lists_what_changed_since_the_snapshot_before_it() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "-i"]).ok();
    env.cli(&["click", "#launcher-fixture"]).ok();
    let run = env.cli(&["snapshot", "--since", "last"]).ok();
    assert!(run.stdout.starts_with("unchanged: "), "{}", run.stdout);
    assert!(run.stdout.contains("added:"), "{}", run.stdout);
    assert!(run.stdout.contains("removed:"), "{}", run.stdout);
    let again = env.cli(&["snapshot", "--since", "last"]).ok();
    assert!(
        again.stdout.lines().count() == 1,
        "the snapshot before it is now this one: {}",
        again.stdout
    );
}

#[test]
fn since_last_in_json_carries_the_diff() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "-i"]).ok();
    let data = env
        .cli(&["--json", "snapshot", "--since", "last"])
        .ok()
        .json()["data"]
        .clone();
    assert_eq!(data["changed"], false, "{data}");
    assert_eq!(data["unchanged"], 3, "{data}");
}

#[test]
fn since_takes_only_last_and_not_with_delta() {
    let env = TestEnv::start("android");
    env.cli(&["snapshot", "--since", "yesterday"]).failed();
    env.cli(&["snapshot", "--since", "last", "--delta"])
        .failed();
}

#[test]
fn grep_keeps_the_lines_that_match_texts_included_though_the_listing_is_interactive() {
    let env = TestEnv::start("android");
    let run = env.cli(&["snapshot", "-i", "--grep", r"\d+:\d+"]).ok();
    assert_eq!(run.stdout, "- text \"12:30\"\n");
    let run = env
        .cli(&["snapshot", "-i", "--grep", "Fixture|Settings"])
        .ok();
    assert_eq!(run.stdout.lines().count(), 2, "{}", run.stdout);
}

#[test]
fn max_lines_cuts_the_listing_and_says_how_many_lines_it_left_out() {
    let env = TestEnv::start("android");
    let run = env.cli(&["snapshot", "-i", "--max-lines", "1"]).ok();
    assert_eq!(
        run.stdout.lines().count(),
        2,
        "a line and the note: {}",
        run.stdout
    );
    assert!(run.stdout.contains("(2 more lines)"), "{}", run.stdout);
    let run = env
        .cli(&["snapshot", "--grep", "ref=", "--max-lines", "1"])
        .ok();
    assert!(
        run.stdout.contains("(2 more matching lines)"),
        "{}",
        run.stdout
    );
}

#[test]
fn grep_in_json_trims_the_listing_and_a_bad_pattern_is_an_invalid_argument() {
    let env = TestEnv::start("android");
    let data = env
        .cli(&["--json", "snapshot", "--grep", "Fixture"])
        .ok()
        .json()["data"]
        .clone();
    assert_eq!(
        data["snapshot"].as_str().map(|s| s.lines().count()),
        Some(1),
        "{data}"
    );
    let failure = env
        .cli(&["--json", "snapshot", "--grep", "("])
        .failed()
        .json();
    assert_eq!(failure["code"], "invalid_argument", "{failure}");
}
