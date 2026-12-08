//! Timing a tap's effects and a settle's end (task 8.9): the spans the
//! benchmark harness reads as tap-dispatch, tap-to-frame-change,
//! tap-to-tree-delta and settle, taken from the daemon's own clock.

mod support;

use serde_json::Value;
use support::{APP, TestEnv, ref_of};

/// How long the fake targets in these tests take to show a change.
const LATENCY: &str = "120";
const LATENCY_MS: f64 = 120.0;

/// A point on the launcher where no element is.
const EMPTY: [&str; 2] = ["204", "600"];

fn slow(fake: &str) -> TestEnv {
    TestEnv::start_with(fake, &[("MOBIPILOT_FAKE_LATENCY_MS", LATENCY)])
}

#[track_caller]
fn ms(data: &Value, key: &str) -> f64 {
    data[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} is not a number of ms in {data}"))
}

/// Taps the launcher's Fixture button, which opens the fixture app, and
/// returns the reply's data.
fn open_fixture(env: &TestEnv, command: &str) -> Value {
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    env.cli(&["--json", command, &fixture]).ok().json()["data"].clone()
}

#[test]
fn a_click_reports_the_first_frame_change_and_the_first_tree_delta() {
    let env = slow("android");
    let data = open_fixture(&env, "click");
    let dispatch = ms(&data, "dispatchMs");
    let frame = ms(&data, "frameChangeMs");
    let tree = ms(&data, "treeDeltaMs");
    assert!(dispatch < LATENCY_MS, "dispatch {dispatch} ms: {data}");
    assert!(
        (LATENCY_MS..1000.0).contains(&frame),
        "the first changed frame comes with the change, {LATENCY} ms after the tap: {data}"
    );
    assert!(
        (LATENCY_MS..1000.0).contains(&tree),
        "the first tree delta comes with the change: {data}"
    );
    assert!(
        ms(&data, "watchedMs") >= frame.max(tree),
        "the daemon watched until both arrived: {data}"
    );
}

#[test]
fn a_tap_reports_the_same_spans_as_a_click() {
    let env = slow("android");
    let data = open_fixture(&env, "tap");
    assert!(ms(&data, "frameChangeMs") >= LATENCY_MS, "{data}");
    assert!(ms(&data, "treeDeltaMs") >= LATENCY_MS, "{data}");
    assert!(ms(&data, "dispatchMs") < LATENCY_MS, "{data}");
}

#[test]
fn an_ios_target_reports_the_tree_delta_its_re_reads_find() {
    let env = slow("ios");
    let data = open_fixture(&env, "click");
    let frame = ms(&data, "frameChangeMs");
    let tree = ms(&data, "treeDeltaMs");
    assert!((LATENCY_MS..1000.0).contains(&frame), "{data}");
    // Simulator windows send no events: the re-read right after the tap
    // comes too early, and the next one follows the changed frames.
    assert!((LATENCY_MS..1000.0).contains(&tree), "{data}");
}

#[test]
fn a_target_without_frames_reports_no_frame_change_rather_than_zero() {
    let env = slow("android:R58M123");
    let data = open_fixture(&env, "click");
    assert!(data.get("frameChangeMs").is_none(), "{data}");
    assert!(ms(&data, "treeDeltaMs") >= LATENCY_MS, "{data}");
}

/// Task 8.13: an emulator's frame stream delivers its first frame a while
/// after the attach, and the first frame is no change, so a tap whose
/// effects came before it would report no frame change. `open` waits for
/// the first frame on a target with a frame source, so the first click
/// after it reports its first frame change.
#[test]
fn the_first_click_after_open_reports_its_first_frame_change() {
    let env = TestEnv::start_with("android", &[("MOBIPILOT_FAKE_FRAME_DELAY_MS", "1200")]);
    env.cli(&["open", APP]).ok();
    let data = env.cli(&["--json", "click", "#tab-list"]).ok().json()["data"].clone();
    assert!(data["frameChangeMs"].is_number(), "{data}");
    assert!(data["treeDeltaMs"].is_number(), "{data}");
}

/// Task 8.15: a Simulator's input session activates on its first input
/// (Bluesky's first click took 957 ms to dispatch while dtuhidd
/// activated), so `open` starts the session and lets it activate: the
/// first click after it dispatches at once.
#[test]
fn the_first_click_after_open_does_not_wait_for_the_input_session() {
    let env = TestEnv::start_with("ios", &[("MOBIPILOT_FAKE_ACTIVATION_MS", "800")]);
    env.cli(&["open", APP]).ok();
    let data = env.cli(&["--json", "click", "#tab-list"]).ok().json()["data"].clone();
    assert!(ms(&data, "dispatchMs") < 400.0, "{data}");
}

#[test]
fn a_tap_that_changes_nothing_reports_neither_span() {
    let env = slow("android");
    let data = env
        .cli(&["--json", "click", EMPTY[0], EMPTY[1]])
        .ok()
        .json()["data"]
        .clone();
    assert!(data.get("frameChangeMs").is_none(), "{data}");
    assert!(data.get("treeDeltaMs").is_none(), "{data}");
    assert!(data["dispatchMs"].is_number(), "{data}");
    assert!(
        ms(&data, "watchedMs") >= 200.0,
        "the daemon watched for the quiet window: {data}"
    );
}

#[test]
fn a_click_prints_its_spans() {
    let env = TestEnv::start("android");
    // On the quiet launcher first: a tap during another tap's transition
    // would see that transition's frames change.
    let nothing = env.cli(&["click", EMPTY[0], EMPTY[1]]).ok();
    assert!(nothing.stdout.contains("no change"), "{}", nothing.stdout);

    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let run = env
        .cli(&["click", &ref_of(&listing, "launcher-fixture")])
        .ok();
    let line = run.stdout.trim_end();
    assert!(
        line.starts_with("✓ Done (hit button \"Fixture\", dispatch "),
        "{line}"
    );
    assert!(line.contains(" ms, first frame change "), "{line}");
    assert!(line.contains(" ms, first tree delta "), "{line}");
    assert!(line.ends_with(" ms)"), "{line}");
}

/// Runs `action`, then `wait --settle` in the same batch, so the wait
/// starts well within the quiet window after the action however slowly
/// processes start, and returns the wait's data.
fn settle_after(env: &TestEnv, action: &str) -> Value {
    let results = env
        .cli(&["--json", "batch", "--bail", action, "wait --settle"])
        .ok()
        .json();
    assert_eq!(results[0]["success"], true, "{results}");
    results[1]["result"].clone()
}

/// The edit is a key pressed into the field in focus, which replies once
/// the key went in: `fill` and `type` reply only once the field has held
/// their text for the quiet window (task 10.23; real-app-fixes, design D3),
/// so a settle after either finds the screen quiet already.
#[test]
fn a_settle_after_an_edit_ended_on_both_signals() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["fill", "#login-username", "agen"]).ok();
    let data = settle_after(&env, "press t");
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(
        data["endedBy"], "both",
        "the edit changed the tree and a frame at once: {data}"
    );
    assert_eq!(data["stillChanging"], serde_json::json!([]));
}

#[test]
fn a_settle_after_a_transition_ended_on_the_frames() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let data = settle_after(&env, "click #tab-list");
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(
        data["endedBy"], "frame",
        "the transition's frames outlast the tree change: {data}"
    );
}

#[test]
fn a_settle_on_a_target_without_frames_ended_on_the_tree() {
    let env = TestEnv::start("android:R58M123");
    env.cli(&["open", APP]).ok();
    let data = settle_after(&env, "click #tab-list");
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(data["endedBy"], "tree", "{data}");
}

#[test]
fn a_settle_that_times_out_names_the_signal_still_changing() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-anim"]).ok();
    let data = env
        .cli(&["--json", "wait", "--settle", "--timeout", "800"])
        .ok()
        .json()["data"]
        .clone();
    assert_eq!(data["settled"], false, "{data}");
    assert_eq!(data["endedBy"], "timeout", "{data}");
    assert_eq!(
        data["stillChanging"],
        serde_json::json!(["frame"]),
        "{data}"
    );
}

/// Design D4 of pass-4-fixes: a settle that stops at its timeout while
/// the fixture's Anim tab keeps its frames changing succeeds, exit status
/// 0, with a warning, `settled: false`, how long it waited before it
/// stopped and why; with `--strict` it fails `settle_timeout`, its data
/// kept. A screen that settles succeeds with `--strict` too, and
/// `--strict` without `--settle` is a usage error.
#[test]
fn a_settle_that_gives_up_says_after_how_long_and_why_and_fails_settle_timeout_with_strict() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "#tab-anim"]).ok();
    let gave_up = env
        .cli(&["--json", "wait", "--settle", "--timeout", "800"])
        .ok()
        .json();
    let data = &gave_up["data"];
    assert_eq!(data["settled"], false, "{gave_up}");
    let stopped = ms(data, "stoppedAfterMs");
    assert!(
        stopped >= 800.0 && stopped == ms(data, "elapsedMs"),
        "{gave_up}"
    );
    assert_eq!(data["reason"], "frames_kept_changing", "{gave_up}");
    assert!(
        gave_up["warning"]
            .as_str()
            .is_some_and(|warning| warning.contains("did not settle within 800 ms")),
        "{gave_up}"
    );
    let strict = env
        .cli(&["--json", "wait", "--settle", "--timeout", "800", "--strict"])
        .failed()
        .json();
    assert_eq!(strict["success"], false, "{strict}");
    assert_eq!(strict["code"], "settle_timeout", "{strict}");
    assert_eq!(strict["data"]["settled"], false, "{strict}");
    assert_eq!(strict["data"]["reason"], "frames_kept_changing", "{strict}");
    assert!(
        strict["error"]
            .as_str()
            .is_some_and(|error| error.contains("did not settle within 800 ms")),
        "{strict}"
    );
    let human = env
        .cli(&["wait", "--settle", "--timeout", "800", "--strict"])
        .failed();
    assert!(
        human.stdout.is_empty() && human.stderr.starts_with("✗ the screen did not settle"),
        "{}{}",
        human.stdout,
        human.stderr
    );
    env.cli(&["click", "#tab-login"]).ok();
    let settled = env
        .cli(&["--json", "wait", "--settle", "--strict"])
        .ok()
        .json();
    assert_eq!(settled["data"]["settled"], true, "{settled}");
    assert!(settled["data"].get("stoppedAfterMs").is_none(), "{settled}");
    assert!(settled["data"].get("reason").is_none(), "{settled}");
    env.cli(&["wait", "--strict"]).failed();
}

#[test]
fn a_settle_on_a_screen_already_quiet_ended_on_nothing() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let data = env.cli(&["--json", "wait", "--settle"]).ok().json()["data"].clone();
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(
        data["endedBy"], "none",
        "open waited the changes out: {data}"
    );
}

#[test]
fn a_settle_prints_the_signal_it_ended_on() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let run = env.cli(&["batch", "click #tab-list", "wait --settle"]).ok();
    let settled = run.stdout.split("\n\n").nth(1).unwrap_or_default();
    assert!(settled.starts_with("✓ Settled after "), "{}", run.stdout);
    assert!(settled.contains(": frames changed last"), "{}", run.stdout);

    env.cli(&["click", "#tab-anim"]).ok();
    let timeout = env.cli(&["wait", "--settle", "--timeout", "500"]).ok();
    assert!(
        timeout.stdout.starts_with("✓ Stopped waiting after "),
        "{}",
        timeout.stdout
    );
    assert!(
        timeout.stdout.contains(": frames kept changing"),
        "{}",
        timeout.stdout
    );
}

/// How long the fake targets of the settles after an input take to show a
/// change: longer than a click's watch waits for its first effect, so that
/// the click replies before its effect comes.
const LATE: &str = "300";

fn late(fake: &str) -> TestEnv {
    TestEnv::start_with(fake, &[("MOBIPILOT_FAKE_LATENCY_MS", LATE)])
}

/// A tap at a point of the fixture's Login tab where no element lies, which
/// changes nothing.
const BARE: &str = "click 200 84";

/// Design D2 of action-verdicts, scenario "A settle right after a press":
/// on the second demo pass `wait --settle` right after the Enter that loads
/// a page settled "after 0.01 ms: nothing changed", before the page came. A
/// settle right after a click whose effect comes 300 ms after it, once the
/// click's watch has given up on it, waits for that effect, then for the
/// quiet window, and names what changed last, the reply naming the click it
/// waited for.
#[test]
fn a_settle_right_after_a_click_waits_for_its_effect_and_names_what_changed_last() {
    let env = late("android");
    env.cli(&["open", APP]).ok();
    let data = settle_after(&env, "click #tab-list");
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(data["input"], "click", "{data}");
    assert_eq!(
        data["endedBy"], "frame",
        "the transition's frames outlast the tree change: {data}"
    );
    assert!(ms(&data, "elapsedMs") >= 150.0, "{data}");
}

/// Design D2 of action-verdicts, scenario "A settle right after a press":
/// a settle right after a click that changed nothing waits for its effect
/// until a second after the click, and says that nothing changed within it.
#[test]
fn a_settle_after_a_click_that_changes_nothing_says_nothing_changed_within_1_s_of_it() {
    let env = late("android");
    env.cli(&["open", APP]).ok();
    let data = settle_after(&env, BARE);
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(data["endedBy"], "none", "{data}");
    assert_eq!(data["input"], "click", "{data}");
    // The click's own watch now runs 900 ms on a change-less tap, so the
    // settle has little of the second left.
    assert!(
        ms(&data, "elapsedMs") <= 500.0,
        "the click's watch already covered the second: {data}"
    );
    let run = env.cli(&["batch", BARE, "wait --settle"]).ok();
    assert!(
        run.stdout
            .contains(": nothing changed within 1 s of the click"),
        "{}",
        run.stdout
    );
}

/// Design D2 of action-verdicts (task 3.5): on this session's Simulator
/// Safari's More menu took its items with its last frame, 273 ms after the
/// frame before, and a settle right after the tap that opened it ended in
/// that pause, so the listing right after held none of the items. On a fake
/// Simulator's menu board, whose menu takes its items 300 ms after its
/// frame took its full size, the listing right after the settle names them.
#[test]
fn a_listing_right_after_a_settle_names_the_items_a_menu_took_after_a_pause() {
    let env = TestEnv::start("ios");
    let screen = "PLACEHOLDER_SCREEN=menu";
    env.cli(&["open", "dev.mobipilot.placeholder", "--env", screen])
        .ok();
    let run = env
        .cli(&[
            "batch",
            "click #placeholder-id-2",
            "wait --settle",
            "snapshot -i",
        ])
        .ok();
    assert!(
        run.stdout.contains("placeholder-item-1") && run.stdout.contains("placeholder-item-3"),
        "{}",
        run.stdout
    );
}

/// Design D2 of action-verdicts: a settle with no input of the session in
/// the last second counts its quiet window alone, ending at once on a quiet
/// screen and naming no input.
#[test]
fn a_settle_with_no_input_in_the_last_second_ends_at_once_on_a_quiet_screen() {
    let env = late("android");
    env.cli(&["open", APP]).ok();
    env.cli(&["click", "200", "84"]).ok();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let data = env.cli(&["--json", "wait", "--settle"]).ok().json()["data"].clone();
    assert_eq!(data["settled"], true, "{data}");
    assert_eq!(data["endedBy"], "none", "{data}");
    assert!(data.get("input").is_none(), "{data}");
    assert!(ms(&data, "elapsedMs") < 100.0, "{data}");
}

/// Design D2 of action-verdicts: `open`'s own settle waits the same way for
/// its launch's first effect. An app already in front, whose screen the
/// replica holds from before the launch and which the fake shows again 300
/// ms after it, settles after it does, not a quiet window after the launch.
#[test]
fn open_s_settle_waits_for_its_launch_s_first_effect() {
    let env = late("android");
    env.cli(&["open", APP]).ok();
    let data = env.cli(&["--json", "open", APP]).ok().json()["data"].clone();
    assert_eq!(data["settled"], true, "{data}");
    assert!(ms(&data, "elapsedMs") >= 450.0, "{data}");
}

/// A Simulator's screen can answer a tap later than the quiet window the
/// watch ends on: the tap is not reported as a change that never came.
#[test]
fn a_simulator_tap_whose_effect_outlasts_the_quiet_window_still_reports_it() {
    let env = TestEnv::start_with("ios", &[("MOBIPILOT_FAKE_LATENCY_MS", "350")]);
    let data = open_fixture(&env, "click");
    assert!(data["treeDeltaMs"].is_number(), "{data}");
    assert!(data["frameChangeMs"].is_number(), "{data}");
}

#[test]
fn a_simulator_tap_that_changes_nothing_still_reports_no_change() {
    let env = TestEnv::start_with("ios", &[("MOBIPILOT_FAKE_LATENCY_MS", "350")]);
    let data = env
        .cli(&["--json", "click", EMPTY[0], EMPTY[1]])
        .ok()
        .json()["data"]
        .clone();
    assert!(data.get("treeDeltaMs").is_none(), "{data}");
    assert!(data.get("frameChangeMs").is_none(), "{data}");
}

/// A settle says how many times it read the tree after it settled and how
/// long those reads took, so that a click slower than its first effect can
/// be told from a settle that kept re-reading a heavy screen.
#[test]
fn a_settle_counts_its_re_reads_and_their_time() {
    let env = TestEnv::start("ios");
    env.cli(&["open", APP]).ok();
    let data = settle_after(&env, "click #tab-list");
    assert!(data["rereads"].is_u64(), "{data}");
    assert!(data["readMs"].is_f64() || data["readMs"].is_u64(), "{data}");
}

/// The delta that follows an action is read at the action's first effect,
/// so a screen that never rests costs the agent no settle's 3 s.
#[test]
fn an_action_whose_screen_never_settles_answers_with_its_delta_at_once() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let started = std::time::Instant::now();
    let run = env.cli_env(&["click", "#tab-anim"], &[("MOBIPILOT_NO_DELTA", "0")]);
    let run = run.ok();
    assert!(
        !run.stderr.contains("did not settle") && run.stdout.contains("id=anim-toggle"),
        "stderr: {}\nstdout: {}",
        run.stderr,
        run.stdout
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(2500),
        "{:?}",
        started.elapsed()
    );
}
