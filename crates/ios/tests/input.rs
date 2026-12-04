//! Tasks 3.8 and 4.5 on the device: input from the host through `dtuhidd`,
//! and through the runner's synthesis, its fallback, when the session asks
//! for it, checked with the runner's tree. The SwiftUI fixture's List tab is
//! in front: a tap on `row-1` opens `detail-1`, a tap on `detail-back`
//! returns, a resting swipe moves the list by about its length, and the home
//! button leaves for the home screen; on the Login tab, keys and the
//! harness's 36 characters, typed and set, land in `login-username`.
//!
//! The runner is `agent-ios`'s, installed from the bundle
//! `MOBIPILOT_IOS_RUNNER_APP` names when the phone has another version.
//! The fixture must be installed.
//! `input_series` is the measurement, run on a quiet host; it checks the taps
//! with frames and the swipe with screenshots, so it needs no runner:
//! `cargo test -p mobipilot-ios --test input -- --ignored --nocapture input_series`.

#![cfg(target_os = "macos")]

mod common;

use std::time::{Duration, Instant};

use common::swiftui::{
    SCALE, SWIFTUI, bounds, center, enter, find, on_the_focused_username, on_the_list_with,
    snapshot, tap_on, wait_for,
};
use ios::{
    AttachOptions, Button, FrameOptions, Frames, ImageFormat, Input, InputPath, IosDriver, Key,
    LaunchOptions, Lifecycle, Modifiers, Point, ScreenshotOptions, Session, Swipe, decode_png,
};
use protocol::message::{Call, KeyParams, TextMethod, TextParams};

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn rank(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}

/// The fixture on its List tab, the runner attached, `row-1` on screen.
fn on_the_list(driver: &IosDriver, udid: &str) {
    on_the_list_with(driver, udid, AttachOptions::new(common::runner()));
}

#[test]
fn a_tap_reaches_the_screen_and_the_home_button_the_home_screen() {
    let Some(udid) = common::gated("a_tap_reaches_the_screen") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    on_the_list(&driver, &udid);
    let (opened, reached) = tap_on(&driver, &udid, "row-1", "detail-1");
    assert!(reached.is_some(), "the tap on row-1 opened detail-1");
    assert!(
        opened.acknowledged < Duration::from_millis(150),
        "{opened:?}"
    );
    let (_, back) = tap_on(&driver, &udid, "detail-back", "row-1");
    assert!(
        back.is_some(),
        "the tap on detail-back returned to the list"
    );

    let home = driver.button(&udid, Button::Home).expect("home is pressed");
    let left = wait_for(&driver, &udid, Duration::from_secs(5), |read| {
        bounds(read, "tab-list").is_none()
    });
    assert!(left.is_some(), "the home press left the fixture");
    eprintln!(
        "tap acknowledged {:.1} ms, detail-1 in the tree {:.0} ms after; home acknowledged {:.1} ms, \
         the fixture gone from the tree {:.0} ms after",
        milliseconds(opened.acknowledged),
        reached.map_or(0.0, milliseconds),
        milliseconds(home.acknowledged),
        left.map_or(0.0, |(_, after)| milliseconds(after))
    );
    driver.release(&udid).expect("releases");
}

/// The tab bar's Login and List buttons on the SE, in points.
const LOGIN_TAB: Point = Point { x: 62.0, y: 606.0 };
const LIST_TAB: Point = Point { x: 124.5, y: 606.0 };

/// The screen now, as packed BGRA of 750 by 1334.
fn pixels(driver: &IosDriver, udid: &str) -> Vec<u8> {
    let shot = driver
        .screenshot(
            udid,
            &ScreenshotOptions {
                max_dimension: 0,
                quality: 90,
                format: ImageFormat::Png,
            },
        )
        .expect("a screenshot");
    let mut out = Vec::new();
    assert_eq!(decode_png(&shot.data, &mut out), Ok((750, 1334)));
    out
}

/// How far the list moved up between `before` and `after`, in pixels: the
/// shift of the rows' text column (x 20 to 300) that matches best, among
/// 0 to 850 rows, over the list's area above the tab bar; a list that flung
/// further matches none well, which the caller reads as a fling.
fn shift(before: &[u8], after: &[u8]) -> usize {
    let (width, top, bottom) = (750, 100, 1100);
    let green = |frame: &[u8], x: usize, y: usize| i32::from(frame[(y * width + x) * 4 + 1]);
    (0..=850)
        .filter(|shift| bottom - shift > top + 140)
        .min_by_key(|&shift| {
            let mut total = 0i64;
            let mut count = 0i64;
            for y in (top..bottom - shift).step_by(2) {
                for x in (20..300).step_by(4) {
                    total += i64::from((green(after, x, y) - green(before, x, y + shift)).abs());
                    count += 1;
                }
            }
            total * 1000 / count.max(1)
        })
        .expect("a shift")
}

/// Waits until `stream` delivers no frame for 400 ms, at most 3 s: the
/// screen is still.
fn settle(stream: &ios::FrameStream) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(3) {
        if stream.next(Duration::from_millis(400)).is_none() {
            return;
        }
    }
}

/// The first frame captured after `requested`, within `wait`.
fn changed_after(
    stream: &ios::FrameStream,
    requested: Instant,
    wait: Duration,
) -> Option<ios::Frame> {
    let deadline = Instant::now() + wait;
    loop {
        let frame = stream.next(deadline.saturating_duration_since(Instant::now()))?;
        if frame.requested >= requested {
            return Some(frame);
        }
    }
}

/// The measured series: 20 taps after 2 warm-up taps, alternating the Login
/// and List tabs, each checked by a changed frame; a resting swipe up the
/// list, its travel measured from two screenshots; and the volume buttons.
/// The guard's load is recorded before and after.
#[test]
#[ignore = "a measurement, run on a quiet host"]
fn input_series() {
    let Some(udid) = common::gated("input_series") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    driver
        .launch(
            &udid,
            SWIFTUI,
            &LaunchOptions::new()
                .env("FIXTURE_INITIAL_TAB", "list")
                .terminating_running(),
        )
        .expect("the SwiftUI fixture launches; install it first");
    std::thread::sleep(Duration::from_secs(2));
    let quiet = common::quiet_host("input_series", Duration::from_secs(90 * 60));
    let before = common::load();
    let stream = driver
        .frames(&udid, &FrameOptions::default())
        .expect("subscribed");
    stream
        .next(Duration::from_secs(3))
        .expect("the first frame");

    // Taps: Login, then List, each changing the screen.
    let mut acknowledged = Vec::new();
    let mut changed = Vec::new();
    let mut missed = 0;
    for index in 0..22 {
        settle(&stream);
        let point = if index % 2 == 0 { LOGIN_TAB } else { LIST_TAB };
        let requested = Instant::now();
        let dispatch = driver.tap(&udid, point).expect("the tap is sent");
        let frame = changed_after(&stream, requested, Duration::from_secs(2));
        if index >= 2 {
            acknowledged.push(milliseconds(dispatch.acknowledged));
            match frame {
                Some(frame) => {
                    changed.push(milliseconds(
                        frame.arrived.saturating_duration_since(requested),
                    ));
                }
                None => missed += 1,
            }
        }
    }
    acknowledged.sort_by(f64::total_cmp);
    changed.sort_by(f64::total_cmp);
    drop(stream);

    // A resting swipe up the list, which the last tap left in front.
    std::thread::sleep(Duration::from_secs(1));
    let still = pixels(&driver, &udid);
    let stroke = Swipe::new(
        Point::new(187.0, 520.0),
        Point::new(187.0, 320.0),
        Duration::from_millis(300),
    )
    .resting();
    let swiped = driver.swipe(&udid, &stroke).expect("the swipe is sent");
    std::thread::sleep(Duration::from_millis(1500));
    let moved = shift(&still, &pixels(&driver, &udid));
    let stroke_pixels = ((stroke.from.y - stroke.to.y) * SCALE) as usize;

    // The volume buttons, each pressed once: whether the screen changed.
    let mut volume = Vec::new();
    for button in [Button::VolumeUp, Button::VolumeDown] {
        std::thread::sleep(Duration::from_secs(3));
        let stream = driver
            .frames(&udid, &FrameOptions::default())
            .expect("subscribed");
        stream
            .next(Duration::from_secs(3))
            .expect("the first frame");
        std::thread::sleep(Duration::from_millis(500));
        while stream.try_next().is_some() {}
        let pressed = driver.button(&udid, button).expect("the button is sent");
        let shown = stream.next(Duration::from_secs(2)).is_some();
        volume.push((button, milliseconds(pressed.acknowledged), shown));
    }
    let after_load = common::load();
    eprintln!(
        "taps: n={} acknowledged p50 {:.1} / p95 {:.1} ms (min {:.1}, max {:.1}); first changed \
         frame captured after the request p50 {:.0} / p95 {:.0} ms after it; missed {missed}",
        acknowledged.len(),
        rank(&acknowledged, 50),
        rank(&acknowledged, 95),
        acknowledged[0],
        acknowledged[acknowledged.len() - 1],
        if changed.is_empty() {
            0.0
        } else {
            rank(&changed, 50)
        },
        if changed.is_empty() {
            0.0
        } else {
            rank(&changed, 95)
        },
    );
    eprintln!(
        "resting swipe: a {stroke_pixels} px stroke over {:?}, acknowledged {:.1} ms; the list \
         moved {moved} px",
        stroke.duration,
        milliseconds(swiped.acknowledged)
    );
    eprintln!("volume: {volume:?}");
    eprintln!(
        "guard: {} checks over {:.0} s, relaxed {}; load before {before:?}, after {after_load:?}",
        quiet.checks,
        quiet.waited.as_secs_f64(),
        quiet.relaxed
    );
    assert_eq!(missed, 0, "every tap reached the screen");
    assert!(rank(&acknowledged, 95) < 150.0, "p95 under 150 ms");
    let ratio = moved as f64 / stroke_pixels as f64;
    assert!(
        (0.8..=1.1).contains(&ratio),
        "the list moved {moved} px for a {stroke_pixels} px stroke"
    );
}

/// The lock button as an Indigo button event, with someone at the phone:
/// whether the phone locks, read from lockdown's `PasswordProtected`, then a
/// wait of up to ten minutes for the person to unlock it.
#[test]
#[ignore = "locks the phone; needs a person to unlock it"]
fn the_lock_button() {
    let Some(udid) = common::gated("the_lock_button") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    let unlocked = |driver: &IosDriver| {
        use ios::Devices;
        driver.require(&udid, ios::Need::Unlocked).is_ok()
    };
    assert!(unlocked(&driver), "the phone is unlocked before the press");
    let pressed = driver
        .button(&udid, Button::Lock)
        .expect("the press is sent");
    let started = Instant::now();
    let mut locked_after = None;
    while started.elapsed() < Duration::from_secs(5) {
        if !unlocked(&driver) {
            locked_after = Some(started.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!(
        "lock button: acknowledged in {:.1} ms; the phone locked: {}",
        milliseconds(pressed.acknowledged),
        locked_after.map_or("no, within 5 s".to_owned(), |after| format!(
            "yes, PasswordProtected true {:.0} ms after the press",
            milliseconds(after)
        ))
    );
    if locked_after.is_some() {
        eprintln!("lock button: UNLOCK THE PHONE NOW (waiting up to ten minutes)");
        let asked = Instant::now();
        while !unlocked(&driver) {
            assert!(asked.elapsed() < Duration::from_secs(600), "not unlocked");
            std::thread::sleep(Duration::from_millis(500));
        }
        eprintln!(
            "lock button: unlocked {:.0} s after the request",
            asked.elapsed().as_secs_f64()
        );
    }
}

/// The harness's text entry (`bench`'s `primitive::TEXT_ENTRY`).
const TEXT_ENTRY: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

/// The text of the field `id`, from the runner's tree.
fn value_of(driver: &IosDriver, udid: &str, id: &str) -> Option<String> {
    let read = snapshot(driver, udid);
    read.windows
        .iter()
        .filter_map(|window| window.root.as_ref())
        .find_map(|root| find(root, id))
        .and_then(|node| node.text.clone())
}

/// Task 4.5: with the session asking for the runner's synthesis, taps,
/// a long press, a resting swipe and keys go through it, acknowledged when
/// it answers, and text goes into the focused field typed, set, and typed
/// when the runner may choose, each method reported and read back whole.
#[test]
fn the_runners_synthesis_taps_presses_swipes_types_and_sets_text() {
    let Some(udid) = common::gated("the_runners_synthesis") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    on_the_list_with(
        &driver,
        &udid,
        AttachOptions::new(common::runner()).input(InputPath::Runner),
    );

    let (opened, reached) = tap_on(&driver, &udid, "row-1", "detail-1");
    assert_eq!(opened.path, InputPath::Runner);
    assert!(reached.is_some(), "the tap on row-1 opened detail-1");
    let (_, back) = tap_on(&driver, &udid, "detail-back", "row-1");
    assert!(
        back.is_some(),
        "the tap on detail-back returned to the list"
    );

    let read = snapshot(&driver, &udid);
    let row = bounds(&read, "row-2").expect("row-2");
    let hold = Duration::from_millis(600);
    let pressed = driver
        .press(&udid, center(row), hold)
        .expect("the press is sent");
    assert_eq!(pressed.path, InputPath::Runner);
    assert!(pressed.acknowledged >= hold, "{pressed:?}");
    if let Some((read, _)) = wait_for(&driver, &udid, Duration::from_millis(800), |read| {
        bounds(read, "detail-back").is_some()
    }) {
        driver
            .tap(
                &udid,
                center(bounds(&read, "detail-back").expect("the back button")),
            )
            .expect("back");
        wait_for(&driver, &udid, Duration::from_secs(3), |read| {
            bounds(read, "row-1").is_some()
        })
        .expect("the list again");
    }

    std::thread::sleep(Duration::from_secs(1));
    let still = pixels(&driver, &udid);
    let stroke = Swipe::new(
        Point::new(187.0, 520.0),
        Point::new(187.0, 320.0),
        Duration::from_millis(300),
    )
    .resting();
    let swiped = driver.swipe(&udid, &stroke).expect("the swipe is sent");
    assert_eq!(swiped.path, InputPath::Runner);
    std::thread::sleep(Duration::from_millis(1500));
    let moved = shift(&still, &pixels(&driver, &udid));
    let stroke_pixels = ((stroke.from.y - stroke.to.y) * SCALE) as usize;

    on_the_focused_username(&driver, &udid);
    let shifted = Key {
        usage: 0x04,
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    };
    let keyed = driver.key(&udid, shifted).expect("the key is sent");
    assert_eq!(keyed.path, InputPath::Runner);
    driver
        .call(
            &udid,
            Call::Key(KeyParams {
                code: 0x05,
                meta: None,
            }),
            Duration::from_secs(10),
        )
        .expect("a key through the runner's call");
    assert_eq!(
        value_of(&driver, &udid, "login-username").as_deref(),
        Some("Ab")
    );

    let mut buttons = Vec::new();
    for button in [Button::VolumeUp, Button::VolumeDown] {
        let pressed = driver.button(&udid, button).expect("the button is pressed");
        assert_eq!(pressed.path, InputPath::Runner);
        buttons.push((button, milliseconds(pressed.acknowledged)));
    }

    let mut entries = Vec::new();
    for mode in [Some(TextMethod::KEYS), Some(TextMethod::DIRECT), None] {
        enter(&driver, &udid, "", Some(TextMethod::DIRECT));
        let (method, took) = enter(&driver, &udid, TEXT_ENTRY, mode);
        let read_back = value_of(&driver, &udid, "login-username");
        entries.push((mode, method, took, read_back.clone()));
        assert_eq!(
            read_back.as_deref(),
            Some(TEXT_ENTRY),
            "{mode:?} landed whole"
        );
    }
    assert_eq!(entries[0].1, TextMethod::KEYS);
    assert_eq!(entries[1].1, TextMethod::DIRECT);
    assert_eq!(
        entries[2].1,
        TextMethod::KEYS,
        "typed when the runner may choose"
    );
    enter(&driver, &udid, "", Some(TextMethod::DIRECT));
    driver.release(&udid).expect("releases");
    eprintln!(
        "through the runner: tap acknowledged {:.1} ms, detail-1 in the tree {:.0} ms after; \
         press of {hold:?} acknowledged {:.1} ms; resting swipe of {stroke_pixels} px \
         acknowledged {:.1} ms, the list moved {moved} px; key {:.1} ms; buttons {buttons:?}; \
         text {:?}",
        milliseconds(opened.acknowledged),
        reached.map_or(0.0, milliseconds),
        milliseconds(pressed.acknowledged),
        milliseconds(swiped.acknowledged),
        milliseconds(keyed.acknowledged),
        entries
            .iter()
            .map(|(mode, method, took, _)| format!(
                "{mode:?} -> {method:?} {:.0} ms",
                milliseconds(*took)
            ))
            .collect::<Vec<_>>()
    );
    let ratio = moved as f64 / stroke_pixels as f64;
    assert!(
        (0.8..=1.1).contains(&ratio),
        "the list moved {moved} px for a {stroke_pixels} px stroke"
    );
}

/// The runner's input measured, on a quiet host: 20 taps through its
/// synthesis after 2 warm-up taps, alternating the Login and List tabs, each
/// checked by a changed frame, as `input_series` checks `dtuhidd`'s; then the
/// harness's 36 characters 20 times typed and 20 times set into
/// `login-username`, each read back. Design D22 puts a tap's dispatch under
/// 150 ms at p95, which the runner's synthesis misses (S10: 294 ms).
#[test]
#[ignore = "a measurement, run on a quiet host"]
fn runner_input_series() {
    let Some(udid) = common::gated("runner_input_series") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    on_the_list_with(
        &driver,
        &udid,
        AttachOptions::new(common::runner()).input(InputPath::Runner),
    );
    std::thread::sleep(Duration::from_secs(2));
    let quiet = common::quiet_host("runner_input_series", Duration::from_secs(90 * 60));
    let before = common::load();
    let stream = driver
        .frames(&udid, &FrameOptions::default())
        .expect("subscribed");
    stream
        .next(Duration::from_secs(3))
        .expect("the first frame");
    let mut acknowledged = Vec::new();
    let mut changed = Vec::new();
    let mut missed = 0;
    for index in 0..22 {
        settle(&stream);
        let point = if index % 2 == 0 { LOGIN_TAB } else { LIST_TAB };
        let requested = Instant::now();
        let dispatch = driver.tap(&udid, point).expect("the tap is sent");
        assert_eq!(dispatch.path, InputPath::Runner);
        let frame = changed_after(&stream, requested, Duration::from_secs(2));
        if index >= 2 {
            acknowledged.push(milliseconds(dispatch.acknowledged));
            match frame {
                Some(frame) => {
                    changed.push(milliseconds(
                        frame.arrived.saturating_duration_since(requested),
                    ));
                }
                None => {
                    missed += 1;
                    let read = snapshot(&driver, &udid);
                    let selected: Vec<String> = ["tab-login", "tab-list"]
                        .into_iter()
                        .filter(|id| {
                            read.windows
                                .iter()
                                .filter_map(|window| window.root.as_ref())
                                .find_map(|root| find(root, id))
                                .is_some_and(|node| {
                                    node.flags.contains(protocol::snapshot::NodeFlags::SELECTED)
                                })
                        })
                        .map(str::to_owned)
                        .collect();
                    eprintln!(
                        "runner tap {index} at {point:?} showed no change within 2 s; \
                         acknowledged in {:.1} ms; selected now {selected:?}",
                        milliseconds(dispatch.acknowledged)
                    );
                }
            }
        }
    }
    drop(stream);
    acknowledged.sort_by(f64::total_cmp);
    changed.sort_by(f64::total_cmp);

    on_the_focused_username(&driver, &udid);
    let mut typed = Vec::new();
    let mut set = Vec::new();
    let mut whole = [0, 0];
    for _ in 0..20 {
        for (slot, mode) in [(0, TextMethod::KEYS), (1, TextMethod::DIRECT)] {
            enter(&driver, &udid, "", Some(TextMethod::DIRECT));
            let (method, took) = enter(&driver, &udid, TEXT_ENTRY, Some(mode));
            assert_eq!(method, mode);
            if value_of(&driver, &udid, "login-username").as_deref() == Some(TEXT_ENTRY) {
                whole[slot] += 1;
            }
            if slot == 0 {
                typed.push(milliseconds(took));
            } else {
                set.push(milliseconds(took));
            }
        }
    }
    enter(&driver, &udid, "", Some(TextMethod::DIRECT));
    let after = common::load();
    driver.release(&udid).expect("releases");
    typed.sort_by(f64::total_cmp);
    set.sort_by(f64::total_cmp);
    eprintln!(
        "runner taps: n={} acknowledged p50 {:.1} / p95 {:.1} ms (min {:.1}, max {:.1}); first \
         changed frame p50 {:.0} / p95 {:.0} ms after the request; missed {missed}",
        acknowledged.len(),
        rank(&acknowledged, 50),
        rank(&acknowledged, 95),
        acknowledged[0],
        acknowledged[acknowledged.len() - 1],
        if changed.is_empty() {
            0.0
        } else {
            rank(&changed, 50)
        },
        if changed.is_empty() {
            0.0
        } else {
            rank(&changed, 95)
        },
    );
    eprintln!(
        "runner text, 36 characters: typed p50 {:.0} / p95 {:.0} ms, {} of 20 whole; set p50 \
         {:.0} / p95 {:.0} ms, {} of 20 whole",
        rank(&typed, 50),
        rank(&typed, 95),
        whole[0],
        rank(&set, 50),
        rank(&set, 95),
        whole[1]
    );
    eprintln!(
        "guard: {} checks over {:.0} s, relaxed {}; load before {before:?}, after {after:?}",
        quiet.checks,
        quiet.waited.as_secs_f64(),
        quiet.relaxed
    );
    assert_eq!(missed, 0, "every tap reached the screen");
    assert_eq!(whole, [20, 20], "every entry landed whole");
}

/// Physical-ios, task 9.7 (design D26), the device check: 120 emptying
/// fills of `login-username` in one session, each the harness's 36
/// characters typed, then set empty, as task 9.6's text probes entered them
/// through the daemon, where the 43rd emptying set stalled every session on
/// a phone whose developer services had degraded
/// (`reports/11.1-ios-device/probes/text-hang-swiftui-*.jsonl`). Every call
/// that fails is printed with its fill and code, and so are the runner's
/// restarts: a stall shows as a set refused `deadline_exceeded`, the next
/// call failing `runner_stalled` and a restart counted, the session going
/// on, and a second stall as `runner_died`, after which the test attaches
/// again. Run once the phone was restarted; it passes when no call failed.
#[test]
#[ignore = "a device check of a few minutes, run after the phone's restart"]
fn one_hundred_twenty_emptying_fills_in_one_session() {
    use ios::Devices;
    let Some(udid) = common::gated("one_hundred_twenty_emptying_fills_in_one_session") else {
        return;
    };
    let _device = common::exclusive();
    let driver = IosDriver::open().expect("the driver opens");
    on_the_list(&driver, &udid);
    on_the_focused_username(&driver, &udid);
    let set = |text: &str, mode: TextMethod| {
        driver.call(
            &udid,
            Call::TextSet(TextParams {
                text: text.to_owned(),
                node: None,
                mode: Some(mode),
            }),
            Duration::from_secs(10),
        )
    };
    let started = Instant::now();
    let mut failed = Vec::new();
    let mut attaches = 1;
    for fill in 0..120 {
        for (text, mode) in [(TEXT_ENTRY, TextMethod::KEYS), ("", TextMethod::DIRECT)] {
            if let Err(error) = set(text, mode) {
                eprintln!(
                    "fill {fill}, {} set: {} after {:.1} s: {error}",
                    if text.is_empty() { "emptying" } else { "typed" },
                    error.code(),
                    started.elapsed().as_secs_f64()
                );
                failed.push((fill, error.code()));
                if error.code() == "runner_died" {
                    driver
                        .attach(&udid, &AttachOptions::new(common::runner()))
                        .expect("attaches again");
                    attaches += 1;
                }
            }
        }
    }
    let runner = driver
        .status(&udid)
        .expect("status")
        .runner
        .expect("a runner");
    eprintln!(
        "120 emptying fills in {:.1} s: {} calls failed {failed:?}; {attaches} attach(es), the \
         last session's runner {} with {} restart(s), last death {:?}",
        started.elapsed().as_secs_f64(),
        failed.len(),
        runner.state.name(),
        runner.restarts,
        runner.last_death
    );
    driver.release(&udid).expect("releases");
    assert!(failed.is_empty(), "every set was answered: {failed:?}");
}
