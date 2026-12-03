//! Settle reliability (task 1 of settle-reliability): a focused field's
//! blinking caret is no frame change, a progress indicator the input
//! brought holds the wait, a window that slides counts as a tree change,
//! and a tree read that takes more than 2 s ends the wait at once with the
//! app named as not answering, instead of waiting out the maximum.

mod support;

use std::time::Duration;

use mirror::testing::{FakeTarget, Step};
use mirror::{
    Action, Mirror, MirrorConfig, SettleOptions, Signal, SnapshotOptions, Target, UNRESPONSIVE_READ,
};
use protocol::event::{EventPayload, TreeChange, TreeChangeKind};
use serde_json::json;
use support::{Screen, ms};

fn content_changed(window: u32) -> Step {
    Step::Event(EventPayload::Tree(TreeChange {
        change: TreeChangeKind::CONTENT,
        window,
        path: vec![0],
    }))
}

/// The form of a React Native app on iOS with the keyboard up and its
/// first field focused, [20, 400, 382, 452] on a 402 x 874 screen.
fn form() -> Screen {
    Screen::load("form-keyboard-ios")
}

fn tap_on(mirror: &mut Mirror, identifier: &str) {
    let snapshot = mirror.snapshot(&SnapshotOptions::interactive()).unwrap();
    let reference = snapshot
        .by_identifier(identifier)
        .unwrap()
        .reference
        .unwrap();
    mirror
        .act(&Action::Tap {
            target: Target::Ref(reference),
            hold: None,
        })
        .unwrap();
}

fn blink(target: &FakeTarget, every: u64, times: u64) {
    for k in 1..=times {
        target.at(ms(every * k), Step::Caret(k % 2));
    }
}

#[test]
fn a_caret_blinking_in_the_focused_field_does_not_keep_the_screen_from_settling() {
    let target = FakeTarget::new(form().read());
    target.at(ms(0), Step::Frame(0));
    blink(&target, 100, 40);
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    tap_on(&mut mirror, "placeholder-id-1");

    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(settle.settled, "{:?}", settle.reason());
    assert!(
        settle.elapsed <= ms(200),
        "settled after {:?}, not once the caret stopped",
        settle.elapsed
    );
    assert_eq!(settle.frame_changes, 0);
}

#[test]
fn the_region_the_frame_source_ignores_is_the_focused_field_as_fractions_of_the_screen() {
    let target = FakeTarget::new(form().read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    mirror.snapshot(&SnapshotOptions::interactive()).unwrap();

    let region = target.ignored_region().expect("a region is ignored");
    let near = |a: f32, b: f32| (a - b).abs() < 0.002;
    assert!(near(region.left, 20.0 / 402.0), "{region:?}");
    assert!(near(region.top, 400.0 / 874.0), "{region:?}");
    assert!(near(region.right, 382.0 / 402.0), "{region:?}");
    assert!(near(region.bottom, 452.0 / 874.0), "{region:?}");
}

#[test]
fn without_a_focused_field_a_blinking_pixel_still_counts_and_a_lost_focus_lifts_the_region() {
    let blurred = form().patched(json!([{"find": "placeholder-id-1", "off": ["focused"]}]));
    let target = FakeTarget::new(blurred.read());
    target.at(ms(0), Step::Frame(0));
    blink(&target, 100, 10);
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    tap_on(&mut mirror, "placeholder-id-1");
    assert_eq!(target.ignored_region(), None);
    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(
        settle.elapsed > ms(1000),
        "frame changes outside a focused field hold the wait"
    );

    let target = FakeTarget::new(form().read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    mirror.snapshot(&SnapshotOptions::interactive()).unwrap();
    assert!(target.ignored_region().is_some());
    target.at(ms(10), Step::Show(blurred.read()));
    target.advance(ms(20));
    mirror.pump().unwrap();
    assert_eq!(target.ignored_region(), None);
}

#[test]
fn a_progress_indicator_the_input_brought_holds_the_wait_until_it_is_gone() {
    let screen = Screen::load("login");
    let spinner = screen.patched(json!([{"insert": "login-status", "node": {
        "class": "android.widget.ProgressBar", "id": "spinner", "bounds": [180, 400, 228, 448]
    }}]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(50), Step::Show(spinner.read()));
    target.at(ms(50), content_changed(1));
    target.at(ms(900), Step::Show(screen.read()));
    target.at(ms(900), content_changed(1));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    tap_on(&mut mirror, "login-submit");

    let settle = mirror
        .settle(&SettleOptions {
            max: Duration::from_secs(3),
            ..SettleOptions::default()
        })
        .unwrap();
    assert!(settle.settled);
    assert!(
        settle.elapsed >= ms(1100),
        "settled after {:?}, 200 ms after the spinner left at 900 ms",
        settle.elapsed
    );
}

#[test]
fn a_progress_indicator_that_never_leaves_ends_at_the_maximum_and_is_named() {
    let screen = Screen::load("login");
    let spinner = screen.patched(json!([{"insert": "login-status", "node": {
        "class": "android.widget.ProgressBar", "id": "spinner", "bounds": [180, 400, 228, 448]
    }}]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(50), Step::Show(spinner.read()));
    target.at(ms(50), content_changed(1));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    tap_on(&mut mirror, "login-submit");

    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(!settle.settled);
    assert_eq!(settle.still_changing, [Signal::Progress]);
    assert_eq!(settle.reason().as_deref(), Some("a progress indicator"));
}

#[test]
fn a_progress_indicator_already_on_screen_before_the_input_does_not_hold_the_wait() {
    let screen = Screen::load("login");
    let spinner = screen.patched(json!([{"insert": "login-status", "node": {
        "class": "android.widget.ProgressBar", "id": "spinner", "bounds": [180, 400, 228, 448]
    }}]));
    let target = FakeTarget::new(spinner.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    mirror.snapshot(&SnapshotOptions::interactive()).unwrap();
    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(settle.settled);
}

#[test]
fn a_window_that_slides_is_a_tree_change_even_when_its_nodes_keep_their_bounds() {
    let screen = form();
    let keyboard = |top: u32| {
        json!({"add_window": {
            "id": 9, "kind": "input_method", "layer": 1, "package": "dev.mobileagent.placeholder",
            "bounds": [0, top, 402, 874], "events": false,
            "root": {"class": "XCUIElementTypeKeyboard", "bounds": [0, 583, 402, 816]}
        }})
    };
    let up = screen.patched(json!([{"remove_window": 9}, keyboard(539)]));
    let sliding = screen.patched(json!([{"remove_window": 9}, keyboard(700)]));
    let target = FakeTarget::new(up.read());
    let mut mirror = Mirror::new(target.backend_without_frames(), MirrorConfig::default());
    mirror.snapshot(&SnapshotOptions::interactive()).unwrap();
    target.at(ms(400), Step::Show(sliding.read()));

    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(settle.settled);
    assert!(settle.tree_changes >= 1, "the slide is a tree change");
    assert!(settle.elapsed >= ms(600), "{:?}", settle.elapsed);
}

#[test]
fn a_tree_read_over_2_s_ends_the_wait_naming_an_app_that_does_not_answer() {
    assert_eq!(UNRESPONSIVE_READ, Duration::from_secs(2));
    let target = FakeTarget::new(Screen::load("login-ios").read());
    let mut mirror = Mirror::new(target.backend_without_frames(), MirrorConfig::default());
    tap_on(&mut mirror, "tab-list");
    target.read_cost(ms(2500));

    let settle = mirror
        .settle(&SettleOptions {
            max: Duration::from_secs(10),
            ..SettleOptions::default()
        })
        .unwrap();
    assert!(!settle.settled);
    assert!(settle.unresponsive.is_some_and(|took| took >= ms(2500)));
    assert!(
        settle.elapsed < Duration::from_secs(4),
        "stopped after {:?}, not at the 10 s maximum",
        settle.elapsed
    );
    assert!(settle.reason().unwrap().contains("does not answer"));
}

#[test]
fn a_read_that_is_slow_but_under_2_s_does_not_count_as_no_answer() {
    let target = FakeTarget::new(Screen::load("login-ios").read());
    let mut mirror = Mirror::new(target.backend_without_frames(), MirrorConfig::default());
    tap_on(&mut mirror, "tab-list");
    target.read_cost(ms(1500));
    let settle = mirror.settle(&SettleOptions::default()).unwrap();
    assert!(settle.unresponsive.is_none());
}
