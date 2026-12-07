//! Task 7.3: what snapshots list. An interactive snapshot keeps only the
//! elements with refs, as agent-browser's `-i`; an actionable element with no
//! label of its own is named by its non-actionable descendants; content
//! scrolled out of view is summarized from off-screen nodes when the read has
//! them and from the protocol's scroll semantics when it does not (task
//! 3.6); a modal cuts what it covers. Lines follow agent-browser:
//! `- role "name" [attrs, ref=eN]`.

mod support;

use mirror::backend::Owner;
use mirror::testing::{FakeTarget, Step};
use mirror::{
    Action, Direction, HintSource, Mirror, MirrorConfig, MirrorError, Snapshot, SnapshotOptions,
    Target, code,
};
use protocol::event::{EventPayload, TreeChange, TreeChangeKind, WindowChangeKind};
use serde_json::json;
use support::{DRAWN_OVER_ON_IOS, Screen, mirror_on, ms, timeline, window_event};

fn full() -> SnapshotOptions {
    SnapshotOptions::full()
}

fn interactive() -> SnapshotOptions {
    SnapshotOptions::interactive()
}

fn lines(text: &[&str]) -> String {
    text.join("\n")
}

fn rows_text(first: u32, last: u32, indent: &str) -> Vec<String> {
    (first..=last)
        .map(|n| format!("{indent}- button \"Row {n}\" [id=row-{n}, ref=e{n}]"))
        .collect()
}

#[test]
fn an_interactive_list_snapshot_lists_visible_rows_and_hints_three_below() {
    let (_, mut mirror) = mirror_on("list");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    let mut expected = rows_text(1, 16, "");
    expected.push("(3 more actionable items below, scroll down to reveal)".to_owned());
    expected.extend(
        [
            "- button \"Login\" [id=tab-login, ref=e17]",
            "- button \"List\" [selected, id=tab-list, ref=e18]",
            "- button \"Big\" [id=tab-big, ref=e19]",
            "- button \"Anim\" [id=tab-anim, ref=e20]",
            "- button \"System\" [id=tab-system, ref=e21]",
        ]
        .map(str::to_owned),
    );
    assert_eq!(snapshot.text, expected.join("\n"));
    assert_eq!(snapshot.hints.len(), 1);
    let hint = &snapshot.hints[0];
    assert_eq!(hint.direction, Direction::Below);
    assert_eq!(hint.count, Some(3));
    assert_eq!(hint.source, HintSource::OffscreenNodes);
    assert!(
        snapshot.by_identifier("row-17").is_none(),
        "rows below the fold are summarized, not listed"
    );
    assert!(snapshot.elements.iter().all(|e| e.reference.is_some()));

    let listing = mirror.snapshot(&full()).unwrap();
    let mut expected = vec![
        "- text \"List\"".to_owned(),
        "- generic [id=list-scroll]".to_owned(),
    ];
    expected.extend(rows_text(1, 16, "  "));
    expected.push("  (3 more actionable items below, scroll down to reveal)".to_owned());
    expected.extend(
        [
            "- button \"Login\" [id=tab-login, ref=e17]",
            "- button \"List\" [selected, id=tab-list, ref=e18]",
            "- button \"Big\" [id=tab-big, ref=e19]",
            "- button \"Anim\" [id=tab-anim, ref=e20]",
            "- button \"System\" [id=tab-system, ref=e21]",
            "- text \"12:30\"",
        ]
        .map(str::to_owned),
    );
    assert_eq!(listing.text, expected.join("\n"));
}

#[test]
fn scroll_semantics_give_the_hint_when_offscreen_rows_are_absent() {
    let screen = Screen::load("list-compose");
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    let mut expected = rows_text(1, 16, "");
    expected.push("(184 more items below, scroll down to reveal)".to_owned());
    assert_eq!(snapshot.text, expected.join("\n"));
    assert_eq!(snapshot.hints[0].source, HintSource::ScrollSemantics);
    assert_eq!(snapshot.hints[0].count, Some(184));

    let near_end = screen.patched(json!([{"find": "row-list", "scroll": {
        "axis": "vertical", "back": true, "forward": true,
        "range": ["items", 0, 199], "position": [181, 196]
    }}]));
    let target = FakeTarget::new(near_end.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    let mut expected = vec!["(181 more items above, scroll up to reveal)".to_owned()];
    expected.extend(rows_text(1, 16, ""));
    expected.push("(3 more items below, scroll down to reveal)".to_owned());
    assert_eq!(snapshot.text, expected.join("\n"));
    let directions: Vec<_> = snapshot
        .hints
        .iter()
        .map(|h| (h.direction, h.count))
        .collect();
    assert_eq!(
        directions,
        [(Direction::Above, Some(181)), (Direction::Below, Some(3))]
    );
}

/// Mid-list a Compose list names no row index: its range gives no count,
/// and the ways it can scroll say where more lies. A position the platform
/// reports as a percentage says it too.
#[test]
fn scroll_semantics_without_an_item_position_say_which_ways_more_lies() {
    let screen = Screen::load("list-compose");
    let mid = screen.patched(json!([{"find": "row-list", "scroll": {
        "axis": "vertical", "back": true, "forward": true, "range": ["items", 0, 199]
    }}]));
    let target = FakeTarget::new(mid.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    let mut expected = vec!["(more items above, scroll up to reveal)".to_owned()];
    expected.extend(rows_text(1, 16, ""));
    expected.push("(more items below, scroll down to reveal)".to_owned());
    assert_eq!(snapshot.text, expected.join("\n"));
    let hints: Vec<_> = snapshot
        .hints
        .iter()
        .map(|h| (h.direction, h.count, h.source))
        .collect();
    assert_eq!(
        hints,
        [
            (Direction::Above, None, HintSource::ScrollSemantics),
            (Direction::Below, None, HintSource::ScrollSemantics)
        ]
    );

    let at_end = screen.patched(json!([{"find": "row-list", "scroll": {
        "axis": "vertical", "range": ["percent", 0, 100], "position": [100, 100]
    }}]));
    let target = FakeTarget::new(at_end.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    let mut expected = vec!["(more items above, scroll up to reveal)".to_owned()];
    expected.extend(rows_text(1, 16, ""));
    assert_eq!(snapshot.text, expected.join("\n"));
}

#[test]
fn an_actionable_container_takes_its_name_from_non_actionable_descendants() {
    let (_, mut mirror) = mirror_on("login");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(
        snapshot.text,
        lines(&[
            "- textbox \"Username\" [id=login-username, ref=e1]",
            "- textbox \"Password\" [id=login-password, ref=e2]",
            "- button \"Sign in\" [id=login-submit, ref=e3]",
            "- button \"Login\" [selected, id=tab-login, ref=e4]",
            "- button \"List\" [id=tab-list, ref=e5]",
            "- button \"Big\" [id=tab-big, ref=e6]",
            "- button \"Anim\" [id=tab-anim, ref=e7]",
            "- button \"System\" [id=tab-system, ref=e8]",
        ])
    );
    let full_listing = mirror.snapshot(&full()).unwrap();
    assert_eq!(
        full_listing
            .elements
            .iter()
            .filter(|e| e.name == "Sign in")
            .count(),
        1,
        "the label that names the button is not listed again"
    );

    let (_, mut compose) = mirror_on("compose-anim");
    let snapshot = compose.snapshot(&interactive()).unwrap();
    assert_eq!(
        snapshot.text,
        lines(&[
            "- switch \"Animate\" [checked=true, id=anim-toggle, ref=e1]",
            "- button \"Login\" [id=tab-login, ref=e2]",
            "- button \"List\" [id=tab-list, ref=e3]",
            "- button \"Big\" [id=tab-big, ref=e4]",
            "- button \"Anim\" [selected, id=tab-anim, ref=e5]",
            "- button \"System\" [id=tab-system, ref=e6]",
        ]),
        "the role and label that Material keeps on child nodes name the tagged container"
    );
}

#[test]
fn a_stale_ref_names_the_element_it_was_issued_for() {
    let screen = Screen::load("login");
    let gone = screen.patched(json!([{"remove": "login-submit"}]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(100), Step::Show(gone.read()));
    target.at(
        ms(100),
        Step::Event(EventPayload::Tree(TreeChange {
            change: TreeChangeKind::CONTENT,
            window: 1,
            path: vec![0],
        })),
    );
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let submit = before
        .by_identifier("login-submit")
        .unwrap()
        .reference
        .unwrap();
    target.advance(ms(150));
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(submit),
            hold: None,
        })
        .unwrap_err();
    assert!(error.to_string().contains("button \"Sign in\""), "{error}");
    let after = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(after.removed_refs, [submit]);
    assert!(
        mirror
            .snapshot(&interactive())
            .unwrap()
            .removed_refs
            .is_empty()
    );
}

#[test]
fn an_alert_cuts_the_content_it_covers() {
    let (_, mut mirror) = mirror_on("alert");
    let snapshot = mirror.snapshot(&full()).unwrap();
    assert_eq!(
        snapshot.text,
        lines(&[
            "- alert \"In-app alert\"",
            "  - text \"In-app alert\"",
            "  - text \"This alert is presented by the app.\"",
            "  - button \"OK\" [id=inapp-alert-ok, ref=e1]",
        ]),
        "the covered screen and tab bar are cut; the nested OK button is folded into its parent"
    );
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        "- button \"OK\" [id=inapp-alert-ok, ref=e1]"
    );
    assert_eq!(snapshot.foreground, Owner::Target);
}

/// `value` without the identifiers that equal `id`, as React Native's alert
/// gives its OK button none.
fn without_identifier(value: &mut serde_json::Value, id: &str) {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("id").is_some_and(|value| value == id) {
                map.remove("id");
            }
            map.values_mut().for_each(|v| without_identifier(v, id));
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|v| without_identifier(v, id)),
        _ => {}
    }
}

/// Physical-ios, task 9.5 (design D26): UIKit's alert controller holds its
/// title and message in a scroll view that its scroll indicators follow, as
/// XCTest lists them, each twice, their accessibility frames 30-point hit
/// areas along the view's edges, the horizontal one wholly over the
/// message. The alert lays out its own views and draws none over its text,
/// so the message is listed once under the alert, after its title: as the
/// Simulator's reader reads the SwiftUI fixture's alert on an iPhone 17
/// (`alert-message-ios`), as the runner reads it on the SE, where the
/// message fits (`alert-message-se`), and as React Native's alert, whose OK
/// button has no identifier, on either. The listings of task 6.1 had the
/// title and the button and not the message, on both platforms.
#[test]
fn an_alerts_message_is_listed_once_under_it_on_the_simulator_and_the_phone() {
    for (fixture, pages) in [
        ("alert-message-ios", "2 pages"),
        ("alert-message-se", "1 page"),
    ] {
        for identified in [true, false] {
            let mut screen = Screen::load(fixture);
            if !identified {
                without_identifier(&mut screen.0, "inapp-alert-ok");
            }
            let target = FakeTarget::new(screen.read());
            let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
            let ok = if identified {
                "  - button \"OK\" [id=inapp-alert-ok, ref=e1]"
            } else {
                "  - button \"OK\" [ref=e1]"
            };
            let vertical = format!("  - text \"Vertical scroll bar, {pages}\": 0%");
            assert_eq!(
                mirror.snapshot(&full()).unwrap().text,
                lines(&[
                    "- alert \"In-app alert\"",
                    "  - text \"In-app alert\"",
                    "  - text \"This alert is presented by the app.\"",
                    &vertical,
                    "  - text \"Horizontal scroll bar, 1 page\": 0%",
                    ok,
                    "  - text \"Vertical scroll bar, 1 page\": 0%",
                    "  - text \"Horizontal scroll bar, 1 page\": 0%",
                ]),
                "{fixture}, the OK button identified: {identified}"
            );
            assert_eq!(
                mirror.snapshot(&interactive()).unwrap().text,
                ok.trim_start(),
                "{fixture}: the screen under the alert is cut"
            );
        }
    }
}

/// A window the snapshot marks modal, an Android dialog here, cuts the
/// application windows below it, and names itself when an action aims at
/// what it covers.
#[test]
fn a_modal_window_cuts_the_application_windows_below_it() {
    let screen = Screen::load("login");
    let dialog = screen.patched(json!([{"add_window": {
        "id": 7, "kind": "application", "layer": 2, "package": "dev.mobipilot.fixture.expo",
        "title": "In-app alert", "bounds": [10, 300, 398, 560], "flags": ["active", "focused"],
        "modal": true,
        "root": {"class": "android.widget.FrameLayout", "bounds": [10, 300, 398, 560], "children": [
            {"class": "android.widget.TextView", "text": "This alert is presented by the app.", "bounds": [26, 320, 382, 360]},
            {"class": "android.widget.Button", "text": "OK", "bounds": [300, 500, 382, 548], "flags": ["clickable", "focusable"]}
        ]}
    }}]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(100), Step::Show(dialog.read()));
    target.at(ms(100), window_event(WindowChangeKind::ADDED, 7));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let submit = before
        .by_identifier("login-submit")
        .unwrap()
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(200))).unwrap();
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert!(snapshot.window(7).unwrap().modal);
    assert!(!snapshot.window(1).unwrap().modal);
    assert!(
        snapshot.text.starts_with("- button \"OK\" [ref="),
        "{}",
        snapshot.text
    );
    assert!(
        snapshot.by_identifier("login-submit").is_none(),
        "the dialog covers the login screen: {}",
        snapshot.text
    );
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(submit),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED);
    assert!(
        error.to_string().contains("dialog \"In-app alert\""),
        "{error}"
    );
}

#[test]
fn acting_on_an_element_an_alert_covers_fails_with_its_code() {
    let screen = Screen::load("login-ios");
    let target = FakeTarget::new(screen.read());
    target.at(ms(100), Step::Show(Screen::load("alert").read()));
    target.at(ms(100), Step::Frame(1));
    target.at(ms(120), Step::Frame(2));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let submit = before
        .by_identifier("login-submit")
        .unwrap()
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(600))).unwrap();
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(submit),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED);
    assert!(
        error.to_string().contains("alert \"In-app alert\""),
        "{error}"
    );
    assert_eq!(
        mirror.resolve(submit).unwrap().identifier.as_deref(),
        Some("login-submit"),
        "the covered element keeps its ref"
    );
    assert!(target.inputs().is_empty());
}

/// Task 10.22: a view the app marks modal inside its window, as Bluesky
/// marks its typeahead, hides what it covers: the Explore page's controls
/// under it get no refs, and the page's scroll hint goes with them. Its
/// siblings outside it stay: the header, a sibling only because React
/// Native flattens the views between them, keeps the search field and
/// Cancel search, and the tab bar lies in another branch, wholly under the
/// keyboard, which counts it (rn-app-fixes, design D38).
#[test]
fn a_view_marked_modal_hides_what_it_covers_and_keeps_what_lies_outside_it() {
    let (_, mut mirror) = mirror_on("bluesky-typeahead");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    for covered in [
        "Placeholder explore action",
        "Placeholder trending topic",
        "Placeholder section action",
        "Placeholder feed 1",
        "Placeholder feed 4",
    ] {
        assert!(
            snapshot.by_name(covered).is_none(),
            "{covered} lies under the typeahead:\n{}",
            snapshot.text
        );
    }
    assert!(snapshot.hints.is_empty(), "{:?}", snapshot.hints);
    for kept in ["Open drawer menu", "Cancel search", "Search for “nobel”"] {
        assert!(
            snapshot.by_name(kept).is_some(),
            "{kept}:\n{}",
            snapshot.text
        );
    }
    for kept in [
        "searchScreenInput",
        "searchTextInputClearBtn",
        "searchAutoCompleteResult-placeholder-1",
        "searchAutoCompleteResult-placeholder-4",
    ] {
        assert!(
            snapshot.by_identifier(kept).is_some(),
            "{kept}:\n{}",
            snapshot.text
        );
    }
    assert_eq!(
        snapshot.refs().len(),
        9,
        "4 in the header, 5 in the typeahead:\n{}",
        snapshot.text
    );
    assert!(
        snapshot
            .text
            .ends_with("\n(5 more actionable items under the keyboard, close it to reveal)"),
        "the tab bar under the keyboard:\n{}",
        snapshot.text
    );
}

/// The Bluesky typeahead fixture without the typeahead, the view it marks
/// modal. Unmarked, the typeahead would still cover the Explore page:
/// XCTest lists it after the page, which it is drawn over (rn-app-fixes,
/// design D31).
fn without_modal_views(screen: &Screen) -> Screen {
    fn prune(node: &mut serde_json::Value) {
        if let Some(children) = node
            .get_mut("children")
            .and_then(serde_json::Value::as_array_mut)
        {
            children.retain(|child| {
                !child["flags"]
                    .as_array()
                    .is_some_and(|flags| flags.iter().any(|flag| flag == "modal"))
            });
            children.iter_mut().for_each(prune);
        }
    }
    let mut value = screen.0.clone();
    for window in value["windows"].as_array_mut().expect("windows") {
        prune(&mut window["root"]);
    }
    Screen(value)
}

#[test]
fn acting_on_an_element_a_view_marked_modal_covers_fails_with_its_code() {
    let screen = Screen::load("bluesky-typeahead");
    let target = FakeTarget::new(without_modal_views(&screen).read());
    target.at(ms(100), Step::Show(screen.read()));
    target.at(ms(100), Step::Frame(1));
    target.at(ms(120), Step::Frame(2));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let feed = before
        .by_identifier("placeholder-feed-1")
        .expect("listed while nothing covers it")
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(600))).unwrap();
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(feed),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED);
    assert!(error.to_string().contains("modal view"), "{error}");
    assert_eq!(
        mirror.resolve(feed).unwrap().identifier.as_deref(),
        Some("placeholder-feed-1"),
        "the covered element keeps its ref"
    );
    assert!(target.inputs().is_empty());
}

/// Task 10.28: on Android a view drawn over its siblings hides what it
/// covers, as Bluesky draws its typeahead over the Explore page. The two
/// have the same bounds and the platform lists the typeahead first, so only
/// the order they are drawn in tells, which the agent passes on as the
/// `on_top` flag. The page's controls under the typeahead get no refs, and
/// the page's scroll hint goes with them; the header beside it and the tab
/// bar drawn over the screen's bottom stay. Gboard's floating toolbar lies
/// wholly over the fourth account's avatar, which it counts, and over part
/// of the rows beside it, which say how much of them shows (rn-app-fixes,
/// design D38).
#[test]
fn a_view_drawn_over_its_siblings_on_android_hides_what_it_covers() {
    let (_, mut mirror) = mirror_on("bluesky-typeahead-android");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    for covered in [
        "Placeholder explore action",
        "Placeholder interests action",
        "Placeholder section action",
        "Placeholder topic 1",
        "Placeholder topic 5",
    ] {
        assert!(
            snapshot.by_name(covered).is_none(),
            "{covered} lies under the typeahead:\n{}",
            snapshot.text
        );
    }
    assert!(snapshot.hints.is_empty(), "{:?}", snapshot.hints);
    for kept in ["Open drawer menu", "Cancel search", "Search for “nobel”"] {
        assert!(
            snapshot.by_name(kept).is_some(),
            "{kept}:\n{}",
            snapshot.text
        );
    }
    for kept in [
        "searchScreenInput",
        "searchTextInputClearBtn",
        "searchAutoCompleteResult-placeholder-1",
        "searchAutoCompleteResult-placeholder-4",
        "bottomBarHomeBtn",
        "bottomBarProfileBtn",
    ] {
        assert!(
            snapshot.by_identifier(kept).is_some(),
            "{kept}:\n{}",
            snapshot.text
        );
    }
    assert_eq!(
        snapshot.refs().len(),
        17,
        "4 in the header, 8 in the typeahead, 5 in the tab bar:\n{}",
        snapshot.text
    );
    let profile = snapshot
        .by_identifier("searchAutoCompleteResult-placeholder-4")
        .unwrap();
    assert_eq!(profile.visible, Some(86));
    assert!(
        snapshot
            .text
            .ends_with("\n(1 more actionable item under the keyboard, close it to reveal)"),
        "the avatar under the toolbar:\n{}",
        snapshot.text
    );
}

/// The Bluesky typeahead fixture on Android without its typeahead.
fn without_typeahead(screen: &Screen) -> Screen {
    fn prune(node: &mut serde_json::Value) {
        if let Some(children) = node
            .get_mut("children")
            .and_then(serde_json::Value::as_array_mut)
        {
            children.retain(|child| child["class"] != "android.widget.AbsListView");
            children.iter_mut().for_each(prune);
        }
    }
    let mut value = screen.0.clone();
    for window in value["windows"].as_array_mut().expect("windows") {
        prune(&mut window["root"]);
    }
    Screen(value)
}

/// The refusal names what a tap at the topic row's centre would land on
/// (rn-app-fixes, design D37): the typeahead's row there, a button.
#[test]
fn acting_on_an_element_a_view_drawn_over_it_covers_fails_with_its_code() {
    let screen = Screen::load("bluesky-typeahead-android");
    let target = FakeTarget::new(without_typeahead(&screen).read());
    target.at(ms(100), Step::Show(screen.read()));
    target.at(
        ms(100),
        Step::Event(EventPayload::Tree(TreeChange {
            change: TreeChangeKind::CONTENT,
            window: 1,
            path: vec![0],
        })),
    );
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let topic = before
        .by_identifier("placeholder-topic-1")
        .expect("listed while nothing covers it")
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(200))).unwrap();
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(topic),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED);
    assert!(
        error
            .to_string()
            .contains("lies under the button \"View placeholder-4's profile\""),
        "{error}"
    );
    assert_eq!(
        mirror.resolve(topic).unwrap().identifier.as_deref(),
        Some("placeholder-topic-1"),
        "the covered element keeps its ref"
    );
    assert!(target.inputs().is_empty());
}

/// With the typeahead gone the tab bar, drawn over the screen's bottom,
/// hides what lies wholly under it and nothing more: the topic row it
/// overlaps stays, and so do the rows scrolled out of the page, which
/// Android gives bounds clipped to nothing, in the page's hint, which also
/// counts the action under the bar, a plain view across the page's bottom,
/// as under the footer (rn-app-fixes, design D50).
#[test]
fn a_bar_drawn_over_a_page_hides_what_lies_wholly_under_it_and_leaves_the_page_its_hint() {
    let screen = without_typeahead(&Screen::load("bluesky-typeahead-android"));
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert!(
        snapshot
            .by_name("Placeholder action under the tab bar")
            .is_none(),
        "{}",
        snapshot.text
    );
    for kept in ["Placeholder explore action", "Placeholder topic 5"] {
        assert!(
            snapshot.by_name(kept).is_some(),
            "{kept}:\n{}",
            snapshot.text
        );
    }
    let hints: Vec<_> = snapshot
        .hints
        .iter()
        .map(|h| (h.direction, h.count))
        .collect();
    assert_eq!(hints, [(Direction::Below, Some(3))], "{}", snapshot.text);
    assert!(
        snapshot.text.contains(
            "(3 more actionable items below, 1 of them under the footer, scroll down to reveal)"
        ),
        "{}",
        snapshot.text
    );
}

/// A view drawn over its siblings that shows nothing, neither a ref nor a
/// name, as the decoration Bluesky draws over a video, hides nothing.
#[test]
fn a_view_drawn_over_its_siblings_that_shows_nothing_hides_nothing() {
    let (_, mut mirror) = mirror_on_json(json!([
        {"class": "android.view.ViewGroup", "bounds": [70, 460, 324, 912], "children": [
            {"class": "android.widget.Button", "desc": "Play video", "bounds": [70, 460, 324, 912], "flags": ["clickable"]},
            {"class": "android.view.ViewGroup", "bounds": [70, 460, 324, 912], "flags": ["on_top"]}
        ]}
    ]));
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        "- button \"Play video\" [ref=e1]"
    );
}

/// Rn-app-fixes D31, scenario "Heading under a fixed footer on iOS": XCTest
/// lists a view's subviews in the order UIKit draws them and reports no
/// occlusion, so on the consent screen only the order and the bounds say
/// that the footer, drawn after the scroll view, lies over the heading
/// scrolled inside Accept and continue's bounds. The heading is left out;
/// the link above the footer and the footer's buttons stay, and so do the
/// scroll view's hints.
#[test]
fn a_footer_drawn_after_a_heading_on_ios_hides_it() {
    let (_, mut mirror) = mirror_on("consent-ios");
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        lines(&[
            "- button \"Placeholder back\" [ref=e1]",
            "- heading \"Placeholder consent\" [ref=e2]",
            "(more items above, scroll up to reveal)",
            "- heading \"Placeholder section 2\" [ref=e3]",
            "- link \"Placeholder policy\" [id=placeholder-policy, ref=e4]",
            "(1 more actionable item below, 1 of them under the footer, scroll down to reveal)",
            "- button \"Accept and continue\" [id=placeholder-accept, ref=e5]",
            "- button \"Placeholder decline\" [ref=e6]",
        ])
    );
}

/// D31: on the create screen a floating button drawn after the list lies
/// over its last row, which is left out and counted in the list's hint as
/// under the button (design D50); the row it only overlaps stays, marked
/// with the share of it a tap reaches (design D45).
#[test]
fn a_floating_button_drawn_after_a_list_on_ios_hides_its_last_row() {
    let (_, mut mirror) = mirror_on("create-ios");
    let mut expected = vec![
        "- button \"Placeholder close\" [ref=e1]".to_owned(),
        "- heading \"Placeholder create\" [ref=e2]".to_owned(),
        "(more items above, scroll up to reveal)".to_owned(),
    ];
    expected.extend((1..=9).map(|n| {
        let visible = if n == 9 { "visible=88%, " } else { "" };
        format!(
            "- button \"Placeholder option {n}\" [{visible}id=placeholder-option-{n}, ref=e{}]",
            n + 2
        )
    }));
    expected.push(
        "(1 more actionable item below, 1 of them under the button \"Placeholder generate\", scroll down to reveal)"
            .to_owned(),
    );
    expected
        .push("- button \"Placeholder generate\" [id=placeholder-generate, ref=e12]".to_owned());
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        expected.join("\n")
    );
}

/// D31, scenario "Card under a sticky header": on the feed the header,
/// drawn after the list, lies over the post scrolled under it, which is
/// left out and counted in the list's hint as behind the header (design
/// D50); the post that only touches the header's edge stays.
#[test]
fn a_sticky_header_drawn_after_a_list_on_ios_hides_the_post_under_it() {
    let (_, mut mirror) = mirror_on("feed-ios");
    let mut expected = vec![
        "(2 more actionable items above, 1 of them behind the header, scroll up to reveal)"
            .to_owned(),
    ];
    expected.extend((3..=8).map(|n| {
        format!(
            "- button \"Placeholder post {n}\" [id=placeholder-post-{n}, ref=e{}]",
            n - 2
        )
    }));
    expected.extend(
        [
            "(more items below, scroll down to reveal)",
            "- heading \"Placeholder feed\" [ref=e7]",
            "- button \"Placeholder compose\" [ref=e8]",
        ]
        .map(str::to_owned),
    );
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        expected.join("\n")
    );
}

/// D31: a ref taken while nothing covered its element is refused once a
/// view drawn after it covers it, naming the view, and no tap goes out: a
/// tap on the consent screen's heading would accept the consent. The
/// refusal does not advise acting on what covers it.
#[test]
fn acting_on_what_a_view_drawn_after_it_covers_on_ios_fails_naming_the_view() {
    for (fixture, covered, cover, named) in DRAWN_OVER_ON_IOS {
        let screen = Screen::load(fixture);
        let target = FakeTarget::new(screen.patched(json!([{"remove": cover}])).read());
        target.at(ms(100), Step::Show(screen.read()));
        target.at(ms(100), Step::Frame(1));
        target.at(ms(120), Step::Frame(2));
        let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
        let before = mirror.snapshot(&interactive()).unwrap();
        let reference = before
            .by_identifier(covered)
            .unwrap_or_else(|| panic!("{fixture}: {covered} is listed while nothing covers it"))
            .reference
            .unwrap();

        mirror.run_until(target.instant(ms(600))).unwrap();
        let error = mirror
            .act(&Action::Tap {
                target: Target::Ref(reference),
                hold: None,
            })
            .expect_err(fixture);
        assert_eq!(error.code(), code::ELEMENT_COVERED, "{fixture}: {error}");
        let message = error.to_string();
        assert!(message.contains(named), "{fixture}: {message}");
        assert!(
            !message.contains(&format!("act on the {named}")),
            "{fixture}: {message}"
        );
        assert_eq!(
            mirror.resolve(reference).unwrap().identifier.as_deref(),
            Some(covered),
            "{fixture}: the covered element keeps its ref"
        );
        assert!(target.inputs().is_empty(), "{fixture}");
    }
}

/// Rn-app-fixes D38, scenario "Control behind a header listed first" (task
/// 3.1; section 3 of the masked listings): XCTest lists a React Native
/// header before the list it is drawn over and reports whole frames, so
/// the rows the list scrolled up past its top lie in the header's frame,
/// out of the list's bounds: the production-app run's 44-point row at 2 points
/// stayed listed, with the two headings below it, counted among the six
/// above the list. A plain view listed before a list, across its top and
/// as wide, is a header the app pins: it covers what lies in its frame.
/// The row and the headings behind it are left out and counted in the
/// list's hint as behind the header (design D50); the header's own
/// controls stay.
#[test]
fn a_header_listed_before_its_list_on_ios_hides_the_rows_scrolled_up_behind_it() {
    let (_, mut mirror) = mirror_on("header-top-ios");
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        lines(&[
            "- button \"placeholder-button-1\" [ref=e1]",
            "- heading \"placeholder-heading-1\" [ref=e2]",
            "(6 more actionable items above, 3 of them behind the header, scroll up to reveal)",
            "- button \"placeholder-button-3\" [ref=e3]",
            "- button \"placeholder-button-4\" [ref=e4]",
            "- heading \"placeholder-heading-4\" [ref=e5]",
            "- generic \"placeholder-generic-1\" [ref=e6]",
            "- textbox \"placeholder-textbox-1\" [focused, id=placeholder-id-2, ref=e7]: placeholder-value-1",
            "- button \"placeholder-button-5\" [visible=70%, id=placeholder-id-3, ref=e8]",
        ])
    );
}

/// D38: a navigation bar listed before the content it is drawn over covers
/// what lies in its frame as a pinned header does, whether or not the
/// content scrolls: the header of the list with the keyboard up as a
/// navigation bar over content that does not scroll.
#[test]
fn a_navigation_bar_listed_before_the_content_on_ios_hides_what_lies_in_it() {
    let mut screen = Screen::load("header-top-ios");
    let content = &mut screen.0["windows"][1]["root"]["children"][0]["children"][0]["children"];
    content[0]["class"] = json!("XCUIElementTypeNavigationBar");
    content[1]["class"] = json!("RCTViewComponentView");
    content[1].as_object_mut().unwrap().remove("scroll");
    content[1]["flags"] = json!([]);
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    for behind in [
        "placeholder-button-2",
        "placeholder-heading-2",
        "placeholder-heading-3",
    ] {
        assert!(
            snapshot.by_name(behind).is_none(),
            "{behind}:\n{}",
            snapshot.text
        );
    }
    assert!(
        snapshot.by_name("placeholder-button-3").is_some(),
        "{}",
        snapshot.text
    );
}

/// D38: UIKit hit-tests a disabled control as an enabled one, and the touch
/// goes nowhere, so a disabled view drawn after a control covers it
/// whatever it shows: the creation tab's primary button (section 1b of the
/// masked listings) as an unlabelled, disabled view holding an unlabelled
/// image, which shows neither a ref nor a name, over the paste control
/// moved up wholly within it. The paste control is left out, and a tap on
/// it is refused naming the disabled control; the button beside it, only
/// partly under the view, stays. The list ends above the tab bar, as the
/// second production-app run read the tab ([`creation_open`]).
#[test]
fn a_disabled_view_drawn_after_a_control_on_ios_hides_it_whatever_it_shows() {
    let screen = creation_open();
    let silent = screen.patched(json!([
        {"find": "placeholder-id-8", "bounds": [205, 712, 382, 760]},
        {"find": "placeholder-id-9", "class": "RCTViewComponentView", "desc": null, "off": ["clickable"],
         "children": [{"class": "XCUIElementTypeImage", "bounds": [181, 716, 221, 756]}]}
    ]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(100), Step::Show(silent.read()));
    target.at(ms(100), Step::Frame(1));
    target.at(ms(120), Step::Frame(2));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let paste = mirror
        .snapshot(&interactive())
        .unwrap()
        .by_identifier("placeholder-id-8")
        .expect("listed before")
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(600))).unwrap();
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert!(
        snapshot.by_identifier("placeholder-id-8").is_none(),
        "{}",
        snapshot.text
    );
    assert!(
        snapshot.by_name("placeholder-button-19").is_some(),
        "{}",
        snapshot.text
    );
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(paste),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(error.to_string().contains("disabled control"), "{error}");
    assert!(target.inputs().is_empty());
}

/// A tap on `reference`: where it landed, or why it was refused.
fn tap_on(mirror: &mut Mirror, reference: mirror::Ref) -> Result<mirror::Point, MirrorError> {
    mirror
        .act(&Action::Tap {
            target: Target::Ref(reference),
            hold: None,
        })
        .map(|outcome| outcome.at.expect("a tap lands at a point"))
}

/// Rn-app-fixes D37, scenario "Heading half under a footer button" (task
/// 3.1; section 1a of the masked listings): the consent screen's ninth
/// heading, 22 points tall, lies with its lower 11 points under the
/// secondary footer button, which declines the consent. The production-app
/// run's tap at its centre landed on that button's top edge and declined
/// the consent. A tap goes to the centre of what of the heading shows, its
/// upper half; with 6 points of it left above the button, fewer than 8, it
/// is refused naming the button, and nothing is tapped. The listing is the
/// screen's as the production-app run read it, the half-covered heading and the
/// texts that straddle the buttons still in it.
#[test]
fn a_tap_on_a_heading_half_under_a_footer_button_lands_on_the_half_that_shows() {
    let screen = Screen::load("consent-footer-ios");
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = mirror.snapshot(&full()).unwrap();
    assert_eq!(listing.text.lines().count(), 31, "{}", listing.text);
    for kept in ["placeholder-text-6", "placeholder-text-8", "\u{e900}"] {
        assert!(listing.by_name(kept).is_some(), "{kept}:\n{}", listing.text);
    }
    let heading = listing
        .by_name("placeholder-heading-9")
        .unwrap()
        .reference
        .unwrap();
    let at = tap_on(&mut mirror, heading).unwrap();
    // The heading spans 33 to 90.33 across and 709 to 731 down, the button
    // from 720 down.
    assert!(
        (at.x - (33.0 + 90.33) / 2.0).abs() < 0.01 && at.y == 714.5,
        "{at}"
    );

    let mut lower = screen.clone();
    lower.0["windows"][0]["root"]["children"][0]["children"][0]["children"][0]["children"][21]["bounds"] =
        json!([33, 714, 90.33, 736]);
    let target = FakeTarget::new(lower.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let heading = mirror
        .snapshot(&interactive())
        .unwrap()
        .by_name("placeholder-heading-9")
        .unwrap()
        .reference
        .unwrap();
    let error = tap_on(&mut mirror, heading).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(
        error
            .to_string()
            .contains("button \"placeholder-button-1\""),
        "{error}"
    );
    assert!(target.inputs().is_empty());
}

/// D37, scenario "Card partly under a sticky header" (task 3.1; section 2
/// of the masked listings): on the feed the card at 41 points, 116 tall,
/// lies 81 points above its list's top, where the header listed before the
/// list is drawn, and the production-app run's tap at its centre landed on the
/// header's heading. A tap goes to the centre of the 30% of the card in
/// view. So it does when the list runs under the header, drawn after it
/// over the list's top.
#[test]
fn a_tap_on_a_card_partly_under_a_sticky_header_lands_on_the_part_in_view() {
    let screen = Screen::load("feed-sticky-ios");
    let mut drawn_over = screen.clone();
    let content = &mut drawn_over.0["windows"][0]["root"]["children"][0]["children"][0]["children"];
    let header = content[0].clone();
    content[1]["bounds"] = json!([0, 0, 402, 791]);
    let list = content[1].clone();
    content[0] = list;
    content[1] = header;
    for screen in [screen, drawn_over] {
        let target = FakeTarget::new(screen.read());
        let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
        let card = mirror
            .snapshot(&interactive())
            .unwrap()
            .by_identifier("placeholder-id-4")
            .expect("the card is listed")
            .reference
            .unwrap();
        let at = tap_on(&mut mirror, card).unwrap();
        assert_eq!((at.x, at.y), (201.0, 139.5), "{at}");
    }
}

/// The creation tab as the second production-app run read it (section 1b of the
/// masked listings): its list ends above the tab bar, which no footer
/// holds, so nothing but the disabled button lies over the paste control.
fn creation_open() -> Screen {
    let mut screen = Screen::load("create-disabled-ios");
    let content = &mut screen.0["windows"][0]["root"]["children"][0]["children"][0]["children"];
    content[1]["bounds"] = json!([0, 122, 402, 791]);
    content[3] = content[3]["children"][0].clone();
    screen
}

/// D37 and D38 (task 3.1; section 1b of the masked listings): on the
/// creation tab the paste control lies 38 of its 48 points under the
/// disabled primary button drawn after the tab's list, and the production-app
/// run's taps at its centre landed on the disabled button, twice, doing
/// nothing. With the list ending above the tab bar, as that run read it,
/// the control stays listed, and a tap goes to the centre of its lower 10
/// points, below the button.
#[test]
fn a_tap_on_a_control_under_a_disabled_button_lands_on_the_part_below_it() {
    let target = FakeTarget::new(creation_open().read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    // The section's 23 lines, and the tab bar's first tab, a tab beside the
    // selected one (design D40).
    assert_eq!(snapshot.text.lines().count(), 24, "{}", snapshot.text);
    let paste = snapshot
        .by_identifier("placeholder-id-8")
        .expect("listed, partly under the button")
        .reference
        .unwrap();
    let at = tap_on(&mut mirror, paste).unwrap();
    assert_eq!((at.x, at.y), (293.5, 769.0), "{at}");
    assert_eq!(target.inputs().len(), 1);
}

/// Rn-app-fixes D57 (task 7.3; task 6.5, N6): a refusal names a cover as
/// the hint counting the element names it, by one function: the sixth
/// production-app run's click on the paste control under the creation tab's
/// footer was refused naming "the overlay" where the hint said "under the
/// footer". On each fixture of D31 the interactive listing's hint and an
/// action on the covered element's ref name the footer, the header or the
/// control over it alike.
#[test]
fn a_refusal_names_a_cover_as_the_hint_counting_the_element_does() {
    for (fixture, covered, cover, named) in DRAWN_OVER_ON_IOS {
        let screen = Screen::load(fixture);
        let target = FakeTarget::new(screen.patched(json!([{"remove": cover}])).read());
        target.at(ms(100), Step::Show(screen.read()));
        target.at(ms(100), Step::Frame(1));
        target.at(ms(120), Step::Frame(2));
        let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
        let reference = mirror
            .snapshot(&interactive())
            .unwrap()
            .by_identifier(covered)
            .unwrap()
            .reference
            .unwrap();
        mirror.run_until(target.instant(ms(600))).unwrap();
        let listing = mirror.snapshot(&interactive()).unwrap();
        let clause = if named == "header" {
            "1 of them behind the header".to_owned()
        } else {
            format!("1 of them under the {named}")
        };
        assert!(
            listing.text.contains(&clause),
            "{fixture}: {}",
            listing.text
        );
        let error = tap_on(&mut mirror, reference).unwrap_err();
        assert!(
            error.to_string().contains(&format!("under the {named}, ")),
            "{fixture}: {error}"
        );
    }
}

/// Rn-app-fixes D57 (task 7.3; task 6.5, N7): a view that covers a control
/// whole leaves it in the full listing at visible=0%, as one a tap reaches
/// none of is, rather than leaving it out: the sixth production-app run's full
/// listing of the creation tab left out the two controls the footer holds
/// while the interactive hint counted them. The full listing's hints count
/// only what it leaves out, so none of what it shows at visible=0%: the
/// heading under the consent screen's footer is listed and counted in no
/// hint of the full listing, and of the six rows above the list behind the
/// header the full listing counts the three above the screen.
#[test]
fn a_control_a_view_covers_whole_stays_in_the_full_listing_at_visible_0() {
    let (_, mut consent) = mirror_on("consent-ios");
    let whole = consent.snapshot(&full()).unwrap();
    let heading = whole
        .by_identifier("placeholder-section-3")
        .unwrap_or_else(|| panic!("the heading under the footer is listed:\n{}", whole.text));
    assert_eq!(heading.visible, Some(0), "{}", whole.text);
    assert!(
        whole
            .text
            .contains("\n  (more items below, scroll down to reveal)\n"),
        "{}",
        whole.text
    );

    let (_, mut list) = mirror_on("header-top-ios");
    let whole = list.snapshot(&full()).unwrap();
    assert!(
        whole
            .text
            .contains("(3 more actionable items above, scroll up to reveal)"),
        "{}",
        whole.text
    );
    let behind = whole
        .elements
        .iter()
        .filter(|e| e.reference.is_some() && e.visible == Some(0))
        .count();
    assert_eq!(behind, 3, "{}", whole.text);
}

/// D38, scenario "Control behind a header listed first": a ref taken while
/// the row lay below the header is refused once the list has scrolled it
/// up behind the header, naming the header as the hint does (design D57),
/// and nothing is tapped.
#[test]
fn acting_on_a_row_behind_a_header_listed_before_its_list_fails_naming_the_header() {
    let screen = Screen::load("header-top-ios");
    let mut below = screen.clone();
    below.0["windows"][1]["root"]["children"][0]["children"][0]["children"][1]["children"][4]["bounds"] =
        json!([38, 126, 364, 170]);
    let target = FakeTarget::new(below.read());
    target.at(ms(100), Step::Show(screen.read()));
    target.at(ms(100), Step::Frame(1));
    target.at(ms(120), Step::Frame(2));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let row = mirror
        .snapshot(&interactive())
        .unwrap()
        .by_identifier("placeholder-id-1")
        .expect("listed below the header")
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(600))).unwrap();
    let error = tap_on(&mut mirror, row).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(error.to_string().contains("under the header"), "{error}");
    assert!(target.inputs().is_empty());
}

/// Rn-app-fixes D45, scenario "Strip clipped by the scroll view" (task 4.3;
/// task 3.7, N6): on the creation tab as the third production-app run met it,
/// the lower 10 points of the paste control and of the button beside it lie
/// below the disabled primary button, under the footer drawn over the
/// list's lower part, outside what the list shows. Neither keeps a part a
/// tap reaches, so the interactive listing leaves both out, the list's hint
/// counting them below, and a tap on the paste control by the ref the full
/// listing gives it is refused naming the disabled button, which a tap at
/// its centre would hit, rather than tapping the strip, which opened
/// nothing in the run.
#[test]
fn a_control_whose_strip_below_a_floating_button_lies_under_a_footer_is_left_out_and_refused() {
    let (target, mut mirror) = mirror_on("create-disabled-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for left in ["placeholder-button-19", "placeholder-button-20"] {
        assert!(listing.by_name(left).is_none(), "{left}:\n{}", listing.text);
    }
    assert!(
        listing
            .text
            .contains("- heading \"placeholder-heading-24\" [ref=e17]\n(2 more actionable items below, 2 of them under the button \"placeholder-button-21\", scroll down to reveal)\n- button \"placeholder-button-21\""),
        "{}",
        listing.text
    );
    let paste = mirror
        .snapshot(&full())
        .unwrap()
        .by_identifier("placeholder-id-8")
        .expect("in the full listing")
        .reference
        .unwrap();
    let error = tap_on(&mut mirror, paste).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(
        error
            .to_string()
            .contains("button \"placeholder-button-21\""),
        "{error}"
    );
    assert!(target.inputs().is_empty());
}

/// Rn-app-fixes D48, scenario "React Native scroll view" (task 5.1; task
/// 4.7, N6): the creation tab as a throwaway screen read on the Simulator
/// gives it, the fourth production-app run's boxes to the point. The scroll
/// view is told by its element type, an `XCUIElementTypeScrollView` inside
/// React Native's `RCTScrollViewComponentView`, which the full listing does
/// not print, an unnamed container: its semantics give the hint after its
/// scroll bars, as the run's listings had it, the horizontal one lying under
/// the footer drawn over the scroll view's lower part. The listing is flat
/// for that reason, not for want of the scroll view.
#[test]
fn a_react_native_scroll_view_is_told_by_its_element_type() {
    let (_, mut mirror) = mirror_on("create-rn-ios");
    let listing = mirror.snapshot(&full()).unwrap();
    assert!(
        listing
            .text
            .contains("- text \"Vertical scroll bar, 2 pages\": 0%\n")
            && listing.text.contains(
                ": 0%\n(more items below, scroll down to reveal)\n- button \"placeholder-generate\""
            ),
        "{}",
        listing.text
    );
    assert!(listing.text.lines().all(|line| !line.starts_with(' ')));
    let [hint] = &listing.hints[..] else {
        panic!("one hint: {:?}", listing.hints);
    };
    assert_eq!(hint.direction, Direction::Below);
    assert_eq!(hint.source, HintSource::ScrollSemantics);
}

/// Rn-app-fixes D48, scenario "React Native scroll view" (task 5.1; task
/// 4.7, N6): on the creation tab the scroll view runs on to the bottom of
/// the screen under the footer, whose view React Native lists holding
/// nothing, the tabs it holds listed after it. The paste control and the
/// button beside it lie 38 of their 48 points under the disabled button,
/// their lower 10 points under the footer, which the run's tap there landed
/// on, opening nothing. The interactive listing leaves both out, the list's
/// hint counting them below; a tap on the paste control by the ref the full
/// listing gives it is refused naming the disabled button, a tap at its
/// centre landing there; and the tabs, listed after the footer's view and
/// drawn over it, stay.
#[test]
fn a_row_under_a_footer_react_native_lists_holding_nothing_is_left_out_and_refused() {
    let (target, mut mirror) = mirror_on("create-rn-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for left in ["placeholder-paste", "placeholder-neighbour"] {
        assert!(
            listing.by_identifier(left).is_none(),
            "{left}:\n{}",
            listing.text
        );
    }
    assert!(
        listing.text.contains(
            "- heading \"placeholder-heading-7\" [ref=e23]\n(2 more actionable items below, 2 of them under the button \"placeholder-generate\", scroll down to reveal)\n- button \"placeholder-generate\" [disabled, id=placeholder-generate, ref=e24]\n- tab \"placeholder-tab-1\" [id=placeholder-tab-1, ref=e25]\n- tab \"placeholder-tab-2\" [selected, id=placeholder-tab-2, ref=e26]\n- tab \"placeholder-tab-3\" [id=placeholder-tab-3, ref=e27]"
        ),
        "{}",
        listing.text
    );
    let paste = mirror
        .snapshot(&full())
        .unwrap()
        .by_identifier("placeholder-paste")
        .expect("in the full listing")
        .reference
        .unwrap();
    let error = tap_on(&mut mirror, paste).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(
        error
            .to_string()
            .contains("button \"placeholder-generate\""),
        "{error}"
    );
    assert!(target.inputs().is_empty());
}

/// Real-app-fixes D2 (task 2.1; the first shape of spike S14): iOS 26 hosts
/// a navigation controller's floating bottom toolbar in a plain container
/// that XCTest lists after the content and gives the window's frame, while
/// it draws only the toolbar, 86 points at the screen's bottom. The rows on
/// screen above the toolbar are listed with their refs and wholly in view,
/// the one the toolbar's top crosses with the share of it that shows, and
/// the toolbar's search field with them; a tap on a row lands at its
/// centre; and the list's hint counts the row the toolbar and the screen's
/// edge leave nothing of, under the toolbar, and nothing under an overlay.
/// The spike's listings of both screens held their bars alone, every row
/// read out of view, and the cover was named an overlay.
#[test]
fn a_container_spanning_the_window_that_draws_only_its_toolbar_hides_no_row_on_ios() {
    let (target, mut mirror) = mirror_on("floating-toolbar-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for n in 1..=8 {
        let id = format!("placeholder-row-{n}");
        let row = listing
            .by_identifier(&id)
            .unwrap_or_else(|| panic!("{id} is listed:\n{}", listing.text));
        assert!(row.reference.is_some(), "{id}:\n{}", listing.text);
        assert_eq!(
            row.visible, None,
            "{id} is wholly in view:\n{}",
            listing.text
        );
    }
    for line in [
        "- button \"Placeholder account\" [id=placeholder-account, ref=",
        "- button \"Placeholder row 9\" [visible=84%, id=placeholder-row-9, ref=",
        "(1 more actionable item below, 1 of them under the toolbar \"Placeholder toolbar\", scroll down to reveal)",
        "- searchbox \"Placeholder search\" [ref=",
    ] {
        assert!(listing.text.contains(line), "{line}:\n{}", listing.text);
    }
    assert!(!listing.text.contains("overlay"), "{}", listing.text);
    let [hint] = &listing.hints[..] else {
        panic!("one hint: {:?}\n{}", listing.hints, listing.text);
    };
    assert_eq!((hint.direction, hint.count), (Direction::Below, Some(1)));

    let row = listing.by_identifier("placeholder-row-1").unwrap();
    let seen = mirror
        .visibility(row.id)
        .expect("the replica holds the row");
    assert_eq!(seen.fraction, 1.0, "{seen:?}");
    assert_eq!(mirror.covered_by(row.id), None);
    let at = tap_on(&mut mirror, row.reference.unwrap()).unwrap();
    assert!(
        (at.x - 201.0).abs() < 0.01 && (at.y - (293.33 + 345.33) / 2.0).abs() < 0.01,
        "{at}"
    );
    assert_eq!(target.inputs().len(), 1);
}

/// Real-app-fixes D2 (task 2.1; the second shape of spike S14): a sheet's
/// content view lists its search bar's view, then a plain view holding a
/// named list of the content view's frame, which XCTest gives the list
/// while its first cell starts 73 points lower, as a content inset under
/// the search bar leaves it. The search field and the profile button beside
/// it are listed, and a tap on the field lands at its centre; the list's
/// cells are listed, a tap on one still reaching it, and its hint counts
/// the cell below the screen alone; and the map's buttons above the sheet,
/// whose transition view spans the window as the map's does, are listed
/// too. The spike's listing left the search field out under the list,
/// refused a click on it naming the list, and counted the map's buttons
/// under an overlay.
#[test]
fn a_list_whose_frame_runs_under_a_search_bar_hides_none_of_the_bar_on_ios() {
    let (target, mut mirror) = mirror_on("search-sheet-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for id in [
        "placeholder-weather",
        "placeholder-modes",
        "placeholder-tracking",
        "placeholder-search-field",
        "placeholder-profile",
        "placeholder-section-1",
        "placeholder-tile-1",
        "placeholder-section-2",
        "placeholder-place",
    ] {
        let element = listing
            .by_identifier(id)
            .unwrap_or_else(|| panic!("{id} is listed:\n{}", listing.text));
        assert_eq!(
            element.visible, None,
            "{id} is wholly in view:\n{}",
            listing.text
        );
    }
    assert!(!listing.text.contains("under the"), "{}", listing.text);
    assert!(
        listing
            .text
            .contains("(1 more actionable item below, scroll down to reveal)"),
        "{}",
        listing.text
    );

    let field = listing.by_identifier("placeholder-search-field").unwrap();
    assert_eq!(mirror.covered_by(field.id), None);
    let at = tap_on(&mut mirror, field.reference.unwrap()).unwrap();
    assert!(
        (at.x - 176.0).abs() < 0.01 && (at.y - (503.67 + 546.0) / 2.0).abs() < 0.01,
        "{at}"
    );
    let section = listing.by_identifier("placeholder-section-1").unwrap();
    let at = tap_on(&mut mirror, section.reference.unwrap()).unwrap();
    assert!((at.x - 65.0).abs() < 0.01 && at.y == 582.5, "{at}");
    assert_eq!(target.inputs().len(), 2);
}

/// Pass-4-fixes D9a (task 3.1): a context menu read while it comes in, as
/// the site's recording run met a map app's recent place: `click` on the
/// menu's Clear was refused as lying under the header, while a screenshot
/// showed it in plain view and a tap at its point hit it. The menu's glass
/// group view, listed after the view that holds the menu's list, holds
/// nothing yet, and the list's frame runs far past the menu. Both menu items
/// are listed in view, and a tap on Clear lands at its centre.
#[test]
fn a_context_menu_read_while_it_comes_in_lists_its_items_in_view_on_ios() {
    let (target, mut mirror) = mirror_on("context-menu-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for id in ["placeholder-share", "placeholder-clear"] {
        let element = listing
            .by_identifier(id)
            .unwrap_or_else(|| panic!("{id} is listed:\n{}", listing.text));
        assert!(element.reference.is_some(), "{id}:\n{}", listing.text);
        assert_eq!(
            element.visible, None,
            "{id} is wholly in view:\n{}",
            listing.text
        );
        assert_eq!(mirror.covered_by(element.id), None, "{id}");
    }
    assert!(!listing.text.contains("under the"), "{}", listing.text);
    let clear = listing.by_identifier("placeholder-clear").unwrap();
    let at = tap_on(&mut mirror, clear.reference.unwrap()).unwrap();
    assert!(
        (at.x - (108.67 + 358.67) / 2.0).abs() < 0.01
            && (at.y - (768.67 + 810.67) / 2.0).abs() < 0.01,
        "{at}"
    );
    assert_eq!(target.inputs().len(), 1);
}

/// Pass-4-fixes D9a (task 3.1): a place card whose fixed header holds its
/// share and close buttons, listed before the place's view of the card's
/// frame, whose scroll view starts with a header of the place's own spanning
/// the card's width. The listing counted both buttons under the place's
/// header, and `click` on the close button was refused, while a tap at its
/// point closed the card. The header's own buttons are listed in view, and
/// a tap on the close button lands at its centre; the place's content is
/// listed as before.
#[test]
fn a_cards_fixed_header_keeps_its_own_buttons_over_the_content_listed_after_it_on_ios() {
    let (target, mut mirror) = mirror_on("card-header-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for id in [
        "placeholder-card-share",
        "placeholder-card-close",
        "placeholder-directions",
        "placeholder-download",
    ] {
        let element = listing
            .by_identifier(id)
            .unwrap_or_else(|| panic!("{id} is listed:\n{}", listing.text));
        assert!(element.reference.is_some(), "{id}:\n{}", listing.text);
        assert_eq!(mirror.covered_by(element.id), None, "{id}");
    }
    for id in ["placeholder-card-share", "placeholder-card-close"] {
        let element = listing.by_identifier(id).unwrap();
        assert_eq!(
            element.visible, None,
            "{id} is wholly in view:\n{}",
            listing.text
        );
    }
    assert!(!listing.text.contains("under the"), "{}", listing.text);
    let close = listing.by_identifier("placeholder-card-close").unwrap();
    let at = tap_on(&mut mirror, close.reference.unwrap()).unwrap();
    assert!(
        (at.x - (336.33 + 378.67) / 2.0).abs() < 0.01
            && (at.y - (503.67 + 546.0) / 2.0).abs() < 0.01,
        "{at}"
    );
    assert_eq!(target.inputs().len(), 1);
}

/// Pass-4-fixes D9b (task 3.2): a clock app's Material time picker in
/// keyboard mode on the API 36 emulator: the minute's chip lies under the
/// minute input's layout, which the agent flags drawn on top and which
/// holds the input's label and an empty frame, the minute's field hidden
/// while the chip shows. `click` on the chip's ref was refused as lying
/// under the overlay, while a tap at its point reached the chip and gave
/// the minute the focus: the layout takes no touch, and Android hands a
/// touch a view does not take to the views under it. The chip is listed in
/// view and a tap on it lands at its centre; the hour's field, inside the
/// hour's layout, is listed as before.
#[test]
fn a_view_drawn_on_top_that_takes_no_touch_leaves_the_chip_under_it_reachable_on_android() {
    let (target, mut mirror) = mirror_on("timepicker-keyboard-android");
    let listing = mirror.snapshot(&interactive()).unwrap();
    let chip = listing
        .by_identifier("placeholder-minute-chip")
        .unwrap_or_else(|| panic!("the minute's chip is listed:\n{}", listing.text));
    assert!(chip.reference.is_some(), "{}", listing.text);
    assert_eq!(chip.visible, None, "wholly in view:\n{}", listing.text);
    assert_eq!(mirror.covered_by(chip.id), None);
    assert!(!listing.text.contains("under the"), "{}", listing.text);
    assert!(
        listing.text.contains("- textbox [focused, ref="),
        "the hour's field:\n{}",
        listing.text
    );
    let at = tap_on(&mut mirror, chip.reference.unwrap()).unwrap();
    assert!(
        (at.x - (185.52 + 281.52) / 2.0).abs() < 0.01
            && (at.y - (409.52 + 489.52) / 2.0).abs() < 0.01,
        "{at}"
    );
    assert_eq!(target.inputs().len(), 1);
}

/// Pass-4-fixes D9a (task 3.1), on iOS 27.0: the same place card, with its
/// fixed header and the place's view each in a plain view of its own frame,
/// the place's view holding its scroll view of the card's frame, as CI's
/// Simulator read it, where the share and close buttons still read covered
/// by the place's header. The header's own buttons are listed in view.
#[test]
fn a_cards_fixed_header_keeps_its_buttons_over_content_wrapped_in_views_of_its_frame_on_ios() {
    let mut screen = Screen::load("card-header-ios");
    let content = &mut screen.0["windows"][0]["root"]["children"][0]["children"][1]["children"][1]
        ["children"][1];
    let children = content["children"].as_array().unwrap().clone();
    let wrap = |child: &serde_json::Value| json!({"class": "XCUIElementTypeOther", "bounds": child["bounds"].clone(), "children": [child.clone()]});
    content["children"] = json!([wrap(&children[0]), wrap(&children[3])]);
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = mirror.snapshot(&interactive()).unwrap();
    for id in ["placeholder-card-share", "placeholder-card-close"] {
        let element = listing
            .by_identifier(id)
            .unwrap_or_else(|| panic!("{id} is listed:\n{}", listing.text));
        assert_eq!(
            element.visible, None,
            "{id} is wholly in view:\n{}",
            listing.text
        );
        assert_eq!(mirror.covered_by(element.id), None, "{id}");
    }
    assert!(!listing.text.contains("under the"), "{}", listing.text);
}

/// The organizations list of section 3 of the masked listings as the third
/// production-app run met it (task 3.7, N7): the header is listed after the
/// view that holds the list rather than before the list, so it pins
/// nothing, and the rows the list has scrolled up behind it lie outside the
/// list's bounds, out of view rather than covered.
fn header_after_its_list() -> Screen {
    let mut screen = Screen::load("header-top-ios");
    let content = &mut screen.0["windows"][1]["root"]["children"][0]["children"][0]["children"];
    let (header, list) = (content[0].clone(), content[1].clone());
    *content = json!([
        {"class": "RCTViewComponentView", "bounds": [0, 0, 402, 874], "children": [list]},
        header,
    ]);
    screen
}

/// Rn-app-fixes D45, scenario "Partly covered elements marked" (task 4.3;
/// task 3.7, N7): the third production-app run's interactive listings gave no
/// sign of the consent screen's heading half under a footer button or of
/// the feed's card 70% under the header, and listed a card scrolled above
/// the list's top and the rows behind the organizations list's header,
/// which a tap reaches none of. The interactive listing marks each element
/// a tap reaches part of with the share it reaches, and leaves out each one
/// it reaches nothing of, which the list's hint counts, whatever covers it:
/// here the header, the status bar's place above it and a list's edge. The
/// keyboard's marks stay as they were (see the keyboard's tests).
#[test]
fn partly_covered_elements_say_how_much_shows_and_those_a_tap_cannot_reach_are_counted() {
    let (_, mut consent) = mirror_on("consent-footer-ios");
    let text = consent.snapshot(&interactive()).unwrap().text;
    assert!(
        text.contains("\n- heading \"placeholder-heading-9\" [visible=50%, ref=e9]\n"),
        "{text}"
    );

    let (_, mut feed) = mirror_on("feed-sticky-ios");
    assert_eq!(
        feed.snapshot(&interactive()).unwrap().text,
        lines(&[
            "- button \"placeholder-button-1\" [id=placeholder-id-1, ref=e1]",
            "- heading \"placeholder-heading-1\" [ref=e2]",
            "- button \"placeholder-button-2\" [id=placeholder-id-2, ref=e3]: placeholder-value-1",
            "(13 more actionable items above, 1 of them behind the header, scroll up to reveal)",
            "- button \"placeholder-button-4\" [visible=30%, id=placeholder-id-4, ref=e4]",
            "- button \"placeholder-button-5\" [id=placeholder-id-5, ref=e5]",
            "- button \"placeholder-button-6\" [id=placeholder-id-6, ref=e6]",
            "- button \"placeholder-button-7\" [id=placeholder-id-7, ref=e7]",
            "(more items below, scroll down to reveal)",
            "- tab \"placeholder-heading-1\" [selected, ref=e8]",
            "- tab \"placeholder-generic-1\" [ref=e9]",
            "- tab \"placeholder-generic-2\" [ref=e10]",
        ])
    );

    let target = FakeTarget::new(header_after_its_list().read());
    let mut organizations = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = organizations.snapshot(&interactive()).unwrap();
    for behind in [
        "placeholder-button-2",
        "placeholder-heading-2",
        "placeholder-heading-3",
    ] {
        assert!(
            listing.by_name(behind).is_none(),
            "{behind}:\n{}",
            listing.text
        );
    }
    assert!(
        listing.text.starts_with(
            "(6 more actionable items above, 3 of them behind the header, scroll up to reveal)\n"
        ),
        "{}",
        listing.text
    );
}

/// Rn-app-fixes D50, N9 of the fourth production-app run (task 5.3; task 4.7):
/// the full listing marked `visible=` for the keyboard's cover alone, while
/// the interactive listing marked every element a tap reaches part of. The
/// full listing marks the heading half under a footer button, the card 70%
/// under the sticky header and the creation tab's paste control, which the
/// floating button and the footer leave nothing of, as the interactive
/// listing does, the share a tap reaches none of at 0%, and keeps every
/// element.
#[test]
fn the_full_listing_marks_what_a_tap_reaches_part_or_none_of_and_keeps_it() {
    let (_, mut consent) = mirror_on("consent-footer-ios");
    let text = consent.snapshot(&full()).unwrap().text;
    assert!(
        text.contains("- heading \"placeholder-heading-9\" [visible=50%, ref="),
        "{text}"
    );

    let (_, mut feed) = mirror_on("feed-sticky-ios");
    let text = feed.snapshot(&full()).unwrap().text;
    assert!(
        text.contains("- button \"placeholder-button-4\" [visible=30%, id=placeholder-id-4, ref="),
        "{text}"
    );
    assert!(
        text.contains("- button \"placeholder-button-3\" [visible=0%, id=placeholder-id-3, ref="),
        "{text}"
    );

    let (_, mut create) = mirror_on("create-rn-ios");
    let listing = create.snapshot(&full()).unwrap();
    for (name, id) in [
        ("placeholder-neighbour", "placeholder-neighbour"),
        ("placeholder-paste", "placeholder-paste"),
    ] {
        assert!(
            listing
                .text
                .contains(&format!("- button \"{name}\" [visible=0%, id={id}, ref=")),
            "{}",
            listing.text
        );
    }
    assert_eq!(listing.text.lines().count(), 34, "{}", listing.text);
}

/// The organizations list of `header_after_its_list` with two controls
/// outside the list, listed before the header, their parts on the screen
/// behind it, as the fourth production-app run met them (task 4.7, N7).
fn two_controls_behind_the_header() -> Screen {
    let mut screen = header_after_its_list();
    let content = screen.0["windows"][1]["root"]["children"][0]["children"][0]["children"]
        .as_array_mut()
        .expect("the screen's views");
    content.insert(
        1,
        json!({"class": "RCTViewComponentView", "bounds": [0, -20, 402, 24], "children": [
            {"class": "XCUIElementTypeButton", "desc": "placeholder-button-8", "bounds": [20, -20, 190, 24], "flags": ["clickable"]},
            {"class": "XCUIElementTypeButton", "desc": "placeholder-button-9", "bounds": [212, -20, 382, 24], "flags": ["clickable"]}
        ]}),
    );
    Screen::from_json(screen.0)
}

/// Rn-app-fixes D50, scenario "Hints agree with the listing" (task 5.3;
/// task 4.7, N7): the interactive listing left out two controls behind a
/// header beside six rows scrolled above, and its hint, "(6 more actionable
/// items above...)", counted the rows alone. Its lines count what a view
/// drawn over an element leaves a tap nothing of, naming the view: the two
/// controls, outside any scroll container, after the header, and, in a
/// container's hint, the creation tab's two controls under the floating
/// button beside nothing scrolled away; the full listing shows them with
/// the share a tap reaches, none.
#[test]
fn the_hints_count_what_a_cover_leaves_nothing_of_and_name_the_cover() {
    let target = FakeTarget::new(two_controls_behind_the_header().read());
    let mut organizations = Mirror::new(target.backend(), MirrorConfig::default());
    let text = organizations.snapshot(&interactive()).unwrap().text;
    assert!(
        text.starts_with(
            "(6 more actionable items above, 3 of them behind the header, scroll up to reveal)\n"
        ) && text.ends_with(
                "- button \"placeholder-button-1\" [ref=e7]\n- heading \"placeholder-heading-1\" [ref=e8]\n(2 more actionable items behind the header)"
            ),
        "{text}"
    );
    let text = organizations.snapshot(&full()).unwrap().text;
    for behind in ["placeholder-button-8", "placeholder-button-9"] {
        assert!(
            text.contains(&format!("- button \"{behind}\" [visible=0%, ref=")),
            "{behind}:\n{text}"
        );
    }

    let (_, mut create) = mirror_on("create-rn-ios");
    let text = create.snapshot(&interactive()).unwrap().text;
    assert!(
        text.contains(
            "(2 more actionable items below, 2 of them under the button \"placeholder-generate\", scroll down to reveal)"
        ),
        "{text}"
    );
}

/// Rn-app-fixes D38, scenario "Elements under the keyboard" (task 3.2;
/// section 5 of the masked listings): the production-app run's interactive
/// listings kept what lay under the keyboard, and its clicks went to the
/// centres of submit buttons 1 to 35% in view. With the keyboard up an
/// element wholly under it is left out of the interactive listing, the
/// hint counting it under the keyboard, and one partly under it is listed
/// with the share of it in view; the full listing keeps both.
#[test]
fn what_lies_under_the_keyboard_is_left_out_and_what_lies_partly_under_it_says_how_much_shows() {
    let screen = Screen::load("form-keyboard-ios");
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        lines(&[
            "(more items above, scroll up to reveal)",
            "- heading \"placeholder-heading-1\" [ref=e1]",
            "- generic \"placeholder-generic-1\" [ref=e2]",
            "- textbox \"placeholder-textbox-1\" [focused, id=placeholder-id-1, ref=e3]: placeholder-value-1",
            "- button \"placeholder-button-1\" [visible=8%, id=placeholder-id-2, ref=e4]",
            "(2 more actionable items under the keyboard, close it to reveal)",
        ])
    );
    let listing = mirror.snapshot(&full()).unwrap();
    for kept in ["placeholder-link-1", "placeholder-link-2"] {
        assert!(listing.by_name(kept).is_some(), "{kept}:\n{}", listing.text);
    }
    assert!(listing.text.ends_with("\n- keyboard"), "{}", listing.text);

    let under =
        screen.patched(json!([{"find": "placeholder-id-2", "bounds": [20, 560, 382, 608]}]));
    let target = FakeTarget::new(under.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let text = mirror.snapshot(&interactive()).unwrap().text;
    assert!(
        !text.contains("placeholder-button-1")
            && text.ends_with("(3 more actionable items under the keyboard, close it to reveal)"),
        "{text}"
    );
}

/// The elements with refs of `listing`'s, by ref.
fn refs_of(listing: &Snapshot) -> Vec<mirror::Ref> {
    listing
        .elements
        .iter()
        .filter_map(|e| e.reference)
        .collect()
}

/// How many elements with refs `listing`'s hints count as left out for a
/// cover: the clauses of its scroll hints, and the lines that count such
/// elements outside any scroll container after the view over them.
fn counted_left_out(listing: &Snapshot) -> u32 {
    let clauses: u32 = listing
        .hints
        .iter()
        .flat_map(|hint| hint.covered.iter().map(|(_, n)| n))
        .sum();
    let lines: u32 = listing
        .text
        .lines()
        .map(str::trim_start)
        .filter(|line| {
            line.starts_with('(')
                && line.contains(" more actionable item")
                && !line.contains("scroll")
                && !line.contains("close it to reveal")
        })
        .map(|line| {
            line[1..]
                .split(' ')
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or_else(|| panic!("a count opens {line}"))
        })
        .sum();
    clauses + lines
}

/// How many elements with refs `listing`'s keyboard line counts as under
/// the keyboard.
fn under_keyboard(listing: &Snapshot) -> usize {
    listing
        .text
        .lines()
        .find(|line| line.contains("under the keyboard, close it to reveal"))
        .and_then(|line| line[1..].split(' ').next()?.parse().ok())
        .unwrap_or(0)
}

/// Rn-app-fixes D54, scenario "Counts agree by construction" (task 6.3;
/// task 5.6, N7): on the organizations list the fifth production-app run met
/// after a fill scrolled it, three rows lie on the screen above the header
/// the app names, outside the list's frame, and the full listing showed
/// them at visible=0% while both hints read "(6 more actionable items above,
/// scroll up to reveal)", saying nothing of the header. A view listed
/// before the list across its top is the header, named or not: the
/// interactive listing's hint says three of them are behind it, and the two
/// listings differ by those three rows alone, the full listing's hint
/// counting what it leaves out, none of them, the three above the screen
/// (task 7.3). A row behind the header's frame, which the header covers
/// whole, is behind the header as well in the interactive listing's hint,
/// and the full listing keeps it at visible=0% (design D57).
#[test]
fn hints_call_a_view_listed_before_the_list_across_its_top_the_header_and_count_what_the_listing_drops()
 {
    let (_, mut mirror) = mirror_on("header-named-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(
        listing.text,
        lines(&[
            "- button \"placeholder-button-1\" [id=placeholder-id-1, ref=e1]",
            "- heading \"placeholder-heading-1\" [ref=e2]",
            "(6 more actionable items above, 3 of them behind the header, scroll up to reveal)",
            "- button \"placeholder-button-3\" [id=placeholder-id-5, ref=e3]",
            "- button \"placeholder-button-4\" [id=placeholder-id-6, ref=e4]",
            "- button \"placeholder-button-5\" [id=placeholder-id-7, ref=e5]",
        ])
    );
    let whole = mirror.snapshot(&full()).unwrap();
    let kept = refs_of(&listing);
    let dropped: Vec<&str> = whole
        .elements
        .iter()
        .filter(|e| e.reference.is_some_and(|r| !kept.contains(&r)))
        .map(|e| {
            assert_eq!(e.visible, Some(0), "{e:?}");
            e.identifier.as_deref().unwrap_or_default()
        })
        .collect();
    assert_eq!(
        dropped,
        ["placeholder-id-2", "placeholder-id-3", "placeholder-id-4"]
    );
    assert!(
        whole
            .text
            .contains("\n(3 more actionable items above, scroll up to reveal)\n"),
        "{}",
        whole.text
    );

    let behind = Screen::load("header-named-ios").patched(json!([
        {"find": "placeholder-id-4", "bounds": [20, 70, 300, 92]}
    ]));
    let target = FakeTarget::new(behind.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = mirror.snapshot(&interactive()).unwrap();
    assert!(
        listing.text.contains(
            "(6 more actionable items above, 3 of them behind the header, scroll up to reveal)"
        ),
        "{}",
        listing.text
    );
    let whole = mirror.snapshot(&full()).unwrap();
    assert!(
        whole
            .text
            .contains("(3 more actionable items above, scroll up to reveal)"),
        "{}",
        whole.text
    );
    assert_eq!(
        whole
            .by_identifier("placeholder-id-4")
            .map(|row| row.visible),
        Some(Some(0)),
        "{}",
        whole.text
    );
}

/// Rn-app-fixes D54 (task 6.3; task 5.6, N7): on the feed the card above
/// the list, whose lower 27.67 points lie on the screen above the header
/// listed before the list, is one of the thirteen rows above, which the
/// full listing shows at visible=0%; the hint says it is behind the header,
/// though no view lies over its centre, which is above the screen.
#[test]
fn the_card_above_the_feed_is_counted_behind_the_header() {
    let (_, mut feed) = mirror_on("feed-sticky-ios");
    let listing = feed.snapshot(&interactive()).unwrap();
    assert!(
        listing.text.starts_with(
            "- button \"placeholder-button-1\" [id=placeholder-id-1, ref=e1]\n- heading \"placeholder-heading-1\" [ref=e2]\n- button \"placeholder-button-2\" [id=placeholder-id-2, ref=e3]: placeholder-value-1\n(13 more actionable items above, 1 of them behind the header, scroll up to reveal)\n"
        ),
        "{}",
        listing.text
    );
}

/// Rn-app-fixes D54 and D57 (tasks 6.3 and 7.3; tasks 5.6 and 6.5, N7): on
/// every fixture the interactive listing's hints count, as left out for a
/// cover, the elements with refs the full listing shows at visible=0%, a
/// view that covers an element whole leaving it in the full listing there,
/// so that the hints and the two listings agree by construction; the fifth
/// production-app run found the feed's hint at 11 against 1 element
/// at visible=0%, and a list's at 6 against 3, and the sixth run's full
/// listing repeated the interactive listing's count while it showed those
/// elements at visible=0%. The full listing's hints count only what it
/// leaves out: none for a cover, and of what both hints count, the
/// interactive listing's count exceeds the full one's by what the full
/// listing shows at visible=0%. The elements with refs the full listing
/// has and the interactive one lacks are those at visible=0% and those
/// wholly under the keyboard, which the keyboard's line counts.
#[test]
fn on_every_fixture_the_hints_count_what_the_interactive_listing_leaves_out() {
    for name in support::screen_names() {
        let (_, mut mirror) = mirror_on(&name);
        let listing = mirror.snapshot(&interactive()).unwrap();
        let whole = mirror.snapshot(&full()).unwrap();
        let kept = refs_of(&listing);
        let dropped: Vec<&mirror::Element> = whole
            .elements
            .iter()
            .filter(|e| e.reference.is_some_and(|r| !kept.contains(&r)))
            .collect();
        let at_zero = dropped.iter().filter(|e| e.visible == Some(0)).count();
        assert_eq!(
            dropped.len(),
            at_zero + under_keyboard(&listing),
            "{name}: what the interactive listing drops is at visible=0% or under the keyboard:\n{}\n\n{}",
            listing.text,
            whole.text
        );
        assert_eq!(
            counted_left_out(&listing),
            u32::try_from(at_zero).unwrap(),
            "{name}: the interactive listing's hints count what it leaves out for a cover, which the full listing shows at visible=0%:\n{}\n\n{}",
            listing.text,
            whole.text
        );
        assert_eq!(
            counted_left_out(&whole),
            0,
            "{name}: the full listing shows what a cover leaves nothing of:\n{}",
            whole.text
        );
        assert_eq!(
            counted(&listing) - counted(&whole),
            u32::try_from(at_zero).unwrap(),
            "{name}: the full listing's hints count only what it leaves out:\n{}\n\n{}",
            listing.text,
            whole.text
        );
    }
}

/// How many elements `listing`'s hints count: the counts of its scroll
/// hints and of the lines that count elements outside any scroll container
/// left out for a cover.
fn counted(listing: &Snapshot) -> u32 {
    let hints: u32 = listing.hints.iter().filter_map(|hint| hint.count).sum();
    let lines: u32 = listing
        .text
        .lines()
        .map(str::trim_start)
        .filter(|line| {
            line.starts_with('(')
                && line.contains(" more actionable item")
                && !line.contains("scroll")
                && !line.contains("close it to reveal")
        })
        .map(|line| {
            line[1..]
                .split(' ')
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(0)
        })
        .sum();
    hints + lines
}

/// Rn-app-fixes D52, scenario "Hardware keyboard connected" (task 6.1): with
/// the Simulator's hardware keyboard connected iOS draws no keys but keeps
/// the keyboard's window while a field has the focus, its keys below the
/// screen, which the reader bounds by what it draws: nothing. The fifth
/// production-app run's sign-in screen read wholly under a keyboard the screen
/// did not show, and taps on fully visible controls were refused. No
/// element lies under such a window, a tap on a tab goes to the tab, and
/// the window counts as no keyboard: the full listing has no keyboard line,
/// and the replica says a keyboard window draws nothing over the screen, as
/// the daemon's keyboard waits read it, where a keyboard with keys keeps
/// the rules of task 3.2.
#[test]
fn a_keyboard_window_that_draws_nothing_covers_nothing_and_counts_as_no_keyboard() {
    let (_, mut mirror) = mirror_on("keyboard-hardware-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    assert!(
        !listing.text.contains("under the keyboard"),
        "{}",
        listing.text
    );
    for identifier in ["tab-login", "tab-list", "tab-big", "tab-anim", "tab-system"] {
        let tab = listing
            .by_identifier(identifier)
            .unwrap_or_else(|| panic!("{identifier} is listed:\n{}", listing.text));
        assert_eq!(mirror.covered_by(tab.id), None, "{identifier}");
        let at = tap_on(&mut mirror, tab.reference.expect("a tab has a ref")).unwrap();
        assert!(
            tab.bounds.contains(at),
            "{identifier} is tapped at {at}, inside {:?}",
            tab.bounds
        );
    }
    let whole = mirror.snapshot(&full()).unwrap();
    assert!(
        !whole.text.lines().any(|line| line == "- keyboard"),
        "no keyboard is listed:\n{}",
        whole.text
    );
    assert!(mirror.keys_hidden(), "a keyboard window draws nothing");

    let (_, mut keys) = mirror_on("form-keyboard-ios");
    let whole = keys.snapshot(&full()).unwrap();
    assert!(whole.text.ends_with("\n- keyboard"), "{}", whole.text);
    assert!(!keys.keys_hidden(), "the keyboard draws its keys");
}

/// The edit menu's fixture with the text effects window's bounds `bounds`,
/// as a read gives them.
fn edit_menu_with_window_at(bounds: serde_json::Value) -> Screen {
    let mut screen = Screen::load("edit-menu-ios");
    let effects = &mut screen.0["windows"][1]["root"]["children"][1];
    assert_eq!(effects["class"], "XCUIElementTypeWindow");
    effects["bounds"] = bounds;
    screen
}

/// Rn-app-fixes D55, scenario "Edit menu up" (task 7.1; task 6.5, N13): with
/// iOS's edit menu up, the text effects window it lives in, the
/// application's second window, spans the screen; the reader bounds it by
/// what it draws, the menu's list, so the menu's cells lie over the strip
/// they draw on and nothing more. The screen's fields and its submit stay
/// listed, the password field partly under the menu marked with the share a
/// tap reaches, and the submit, which the menu does not cover, is reached
/// whole and tapped at its centre, where the sixth production-app run's listing
/// held the menu's cells alone and every element of the screen read out of
/// view.
#[test]
fn the_edit_menu_covers_the_strip_its_cells_draw_on_and_the_screen_stays_listed() {
    let (target, mut mirror) = mirror_on("edit-menu-ios");
    let listing = mirror.snapshot(&interactive()).unwrap();
    for line in [
        "- textbox \"Username\" [focused, id=login-username, ref=e1]: agent",
        "- textbox \"Password\" [visible=12%, id=login-password, ref=e2]",
        "- button \"Sign in\" [id=login-submit, ref=e3]",
        "- cell \"Select\" [ref=e5]",
    ] {
        assert!(
            listing.text.lines().any(|listed| listed == line),
            "{line} is listed:\n{}",
            listing.text
        );
    }
    assert!(!listing.text.contains("header"), "{}", listing.text);
    let submit = listing.by_identifier("login-submit").unwrap();
    assert_eq!(mirror.covered_by(submit.id), None);
    assert_eq!(mirror.visibility(submit.id).unwrap().fraction, 1.0);
    let at = tap_on(&mut mirror, submit.reference.unwrap()).unwrap();
    assert_eq!(
        (at.x, at.y),
        (submit.bounds.center().x, submit.bounds.center().y)
    );
    assert_eq!(target.inputs().len(), 1);
}

/// Rn-app-fixes D55 (task 7.1; task 6.5, N13): a window of the application
/// listed after its own, as the text effects window is, is no header and no
/// footer, whatever its bounds: one of the sixth production-app run's listings
/// with the edit menu up counted the screen's elements "(4 more actionable
/// items behind the header)", the window spanning the screen as the reader
/// gave it before task 7.1. A window over the screen is a shape the reader
/// stopped giving at that task, which bounds the window by what it draws,
/// and the test keeps its point, no header or footer named, under the host
/// rule (real-app-fixes, design D2): the window holds the application's own
/// within its frame and shows nothing itself, so it covers what its menu
/// draws, the cells and the Back and Forward buttons beside them, and the
/// screen's elements stay listed, the password field with the share of it
/// the menu leaves, none left out for a cover.
#[test]
fn a_hint_never_calls_a_window_over_the_screen_a_header() {
    let spanning = edit_menu_with_window_at(json!([0, 0, 402, 874]));
    let target = FakeTarget::new(spanning.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = mirror.snapshot(&interactive()).unwrap();
    assert!(
        !listing.text.contains("header") && !listing.text.contains("footer"),
        "{}",
        listing.text
    );
    assert_eq!(counted_left_out(&listing), 0, "{}", listing.text);
    for line in [
        "- textbox \"Username\" [focused, id=login-username, ref=e1]: agent",
        "- textbox \"Password\" [visible=2%, id=login-password, ref=e2]",
        "- button \"Sign in\" [id=login-submit, ref=e3]",
    ] {
        assert!(listing.text.contains(line), "{line}:\n{}", listing.text);
    }
}

/// Rn-app-fixes D55 (task 7.1): a control wholly under the edit menu's
/// strip is left out of the interactive listing and counted under what
/// covers it, never behind a header, and an action on it is refused
/// naming what a tap at its centre would land on, the menu's cell there.
#[test]
fn a_control_wholly_under_the_edit_menu_is_left_out_and_refused_naming_the_menu() {
    let screen = Screen::load("edit-menu-ios");
    let under = screen.patched(json!([{"find": "login-password", "bounds": [100, 128, 160, 162]}]));
    let target = FakeTarget::new(screen.read());
    target.at(ms(100), Step::Show(under.read()));
    target.at(ms(100), Step::Frame(1));
    target.at(ms(120), Step::Frame(2));
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let password = mirror
        .snapshot(&interactive())
        .unwrap()
        .by_identifier("login-password")
        .expect("the password field is listed partly under the menu")
        .reference
        .unwrap();

    mirror.run_until(target.instant(ms(600))).unwrap();
    let listing = mirror.snapshot(&interactive()).unwrap();
    assert!(
        listing.by_identifier("login-password").is_none(),
        "{}",
        listing.text
    );
    assert!(!listing.text.contains("header"), "{}", listing.text);
    assert_eq!(counted_left_out(&listing), 1, "{}", listing.text);
    let error = tap_on(&mut mirror, password).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(error.to_string().contains("\"Select\""), "{error}");
    assert!(target.inputs().is_empty());
}

/// D37 and D38 (task 3.2; section 5 of the masked listings): a tap on a
/// submit button partly under the keyboard goes to the part of it in view:
/// 17 of its 48 points above the keyboard's top, 35%, take the tap at their
/// centre, where the production-app run's tap at the button's centre hit the
/// keyboard; 3.67 points, 8%, are too few, and the tap is refused naming
/// the keyboard, which a tap at the button's centre would land on; a
/// button wholly under the keyboard is out of view.
#[test]
fn a_tap_on_a_button_partly_under_the_keyboard_lands_on_what_shows_or_is_refused_naming_it() {
    let screen = Screen::load("form-keyboard-ios");
    let submit_in = |screen: &Screen| {
        let target = FakeTarget::new(screen.read());
        let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
        let submit = mirror
            .snapshot(&full())
            .unwrap()
            .by_identifier("placeholder-id-2")
            .expect("the submit button")
            .reference
            .unwrap();
        (target, mirror, submit)
    };
    let third =
        screen.patched(json!([{"find": "placeholder-id-2", "bounds": [20, 522, 382, 570]}]));
    let (_, mut mirror, submit) = submit_in(&third);
    let at = tap_on(&mut mirror, submit).unwrap();
    assert_eq!((at.x, at.y), (201.0, 530.5), "{at}");

    let (target, mut mirror, submit) = submit_in(&screen);
    let error = tap_on(&mut mirror, submit).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_COVERED, "{error}");
    assert!(error.to_string().contains("under the keyboard"), "{error}");
    assert!(target.inputs().is_empty());

    let under =
        screen.patched(json!([{"find": "placeholder-id-2", "bounds": [20, 560, 382, 608]}]));
    let (target, mut mirror, submit) = submit_in(&under);
    let error = tap_on(&mut mirror, submit).unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_OFFSCREEN, "{error}");
    assert!(target.inputs().is_empty());
}

/// Rn-app-fixes D35: XCTest reports a React Native text as a text whose
/// only child is its own text, a heading likewise without its identifier,
/// and UIKit's scroll bars as elements whose only child repeats them. The
/// full listing shows each once, and the heading's repeat gets no ref.
#[test]
fn a_text_a_scroll_bar_and_a_heading_that_repeat_themselves_are_listed_once() {
    let (_, mut mirror) = mirror_on("members-ios");
    assert_eq!(
        mirror.snapshot(&full()).unwrap().text,
        lines(&[
            "- button \"Placeholder back\" [ref=e1]",
            "- heading \"Placeholder members\" [id=placeholder-members-title, ref=e2]",
            "- text \"Placeholder 2 selected\"",
            "- generic [id=placeholder-members-list]",
            "  - checkbox \"Placeholder member 1\" [checked=true, ref=e3]",
            "    - text \"Placeholder member 1\"",
            "  - checkbox \"Placeholder member 2\" [checked=true, ref=e4]",
            "    - text \"Placeholder member 2\"",
            "  - checkbox \"Placeholder member 3\" [checked=false, ref=e5]",
            "    - text \"Placeholder member 3\"",
            "  - checkbox \"Placeholder member 4\" [checked=false, ref=e6]",
            "  - text \"Vertical scroll bar, 1 page\": 0%",
            "  - text \"Horizontal scroll bar, 1 page\": 0%",
            "- button \"Placeholder add members\" [ref=e7]",
        ])
    );
    let (_, mut tabs) = mirror_on("tabbar-ios");
    let listing = tabs.snapshot(&full()).unwrap().text;
    assert_eq!(
        listing
            .lines()
            .filter(|line| line.trim_start() == "- text \"Placeholder tab 2\"")
            .count(),
        1,
        "{listing}"
    );
}

#[test]
fn a_system_alert_reports_system_ui_as_the_foreground() {
    let (_, mut mirror) = mirror_on("system-alert");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(
        snapshot.foreground,
        Owner::System("com.apple.springboard".to_owned())
    );
    assert_eq!(
        snapshot.text,
        lines(&[
            "- button \"Allow Once\" [ref=e1]",
            "- button \"Allow While Using App\" [ref=e2]",
            "- button \"Don’t Allow\" [ref=e3]",
        ])
    );
    let listing = mirror.snapshot(&full()).unwrap();
    assert!(
        !listing.text.contains("12:30"),
        "the alert covers SpringBoard's own content"
    );
}

#[test]
fn the_full_listing_follows_agent_browser_lines() {
    let tl = timeline("events-typing");
    let target = tl.target();
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let snapshot = mirror.snapshot(&full()).unwrap();
    assert_eq!(
        snapshot.text,
        lines(&[
            "- text \"Login\"",
            "- textbox \"Username\" [id=login-username, ref=e1]",
            "- textbox \"Password\" [id=login-password, ref=e2]",
            "- button \"Sign in\" [id=login-submit, ref=e3]",
            "- text \"Signed out\" [id=login-status]",
            "- button \"Login\" [selected, id=tab-login, ref=e4]",
            "- button \"List\" [id=tab-list, ref=e5]",
            "- button \"Big\" [id=tab-big, ref=e6]",
            "- button \"Anim\" [id=tab-anim, ref=e7]",
            "- button \"System\" [id=tab-system, ref=e8]",
            "- text \"12:30\"",
        ])
    );
    mirror.run_until(target.instant(ms(530))).unwrap();
    let typing = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(
        typing.text.lines().take(2).collect::<Vec<_>>(),
        [
            "- textbox \"Username\" [id=login-username, ref=e1]: alice",
            "- textbox \"Password\" [focused, id=login-password, ref=e2]: •••••••",
        ]
    );

    let (_, mut odd) = mirror_on_json(json!([
        {"class": "android.widget.Button", "text": "Say \"hi\"\nnow", "bounds": [16, 16, 392, 64], "flags": ["clickable"]},
        {"class": "android.widget.CheckBox", "text": "Agree\u{00a0}to\u{200b} terms", "bounds": [16, 80, 392, 128], "flags": ["clickable", "checkable"]},
        {"class": "android.widget.Button", "text": "Pay", "bounds": [16, 144, 392, 192], "flags": ["clickable"], "off": ["enabled"]},
        {"class": "android.widget.EditText", "id": "a b", "desc": "Note", "text": "x", "bounds": [16, 208, 392, 256], "flags": ["clickable", "editable"]}
    ]));
    assert_eq!(
        odd.snapshot(&interactive()).unwrap().text,
        lines(&[
            "- button \"Say \\\"hi\\\"\\nnow\" [ref=e1]",
            "- checkbox \"Agree to terms\" [checked=false, ref=e2]",
            "- button \"Pay\" [disabled, ref=e3]",
            "- textbox \"Note\" [id=\"a b\", ref=e4]: x",
        ])
    );
}

/// A mirror over one application window holding `children` under its root.
fn mirror_on_json(children: serde_json::Value) -> (FakeTarget, Mirror) {
    let screen = Screen::from_json(json!({
        "backend": {"name": "android-agent"},
        "scale": 2.625,
        "windows": [{
            "id": 1, "kind": "application", "layer": 1, "bounds": [0, 0, 408, 912], "flags": ["active"],
            "root": {"class": "android.widget.FrameLayout", "bounds": [0, 0, 408, 912], "children": children}
        }]
    }));
    let target = FakeTarget::new(screen.read());
    let mirror = Mirror::new(target.backend(), MirrorConfig::default());
    (target, mirror)
}

#[test]
fn an_empty_listing_says_so_as_agent_browser_does() {
    let (_, mut mirror) = mirror_on_json(json!([
        {"class": "android.widget.TextView", "text": "Nothing to do", "bounds": [16, 16, 392, 64]}
    ]));
    assert_eq!(
        mirror.snapshot(&interactive()).unwrap().text,
        "(no interactive elements)"
    );
    let (_, mut empty) = mirror_on_json(json!([]));
    assert_eq!(empty.snapshot(&full()).unwrap().text, "(empty screen)");
}

#[test]
fn the_keyboard_window_is_listed_as_one_line() {
    let screen = Screen::load("login").patched(json!([{"add_window": {
        "id": 9, "kind": "input_method", "layer": 2, "package": "com.google.android.inputmethod.latin",
        "title": "Keyboard", "bounds": [0, 600, 408, 912],
        "root": {"class": "android.widget.FrameLayout", "bounds": [0, 600, 408, 912], "children": [
            {"class": "android.widget.Button", "desc": "q", "bounds": [0, 640, 40, 690], "flags": ["clickable"]},
            {"class": "android.widget.Button", "desc": "w", "bounds": [40, 640, 80, 690], "flags": ["clickable"]}
        ]}
    }}]));
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let listing = mirror.snapshot(&full()).unwrap();
    assert_eq!(
        listing.text.lines().filter(|l| *l == "- keyboard").count(),
        1
    );
    assert!(!listing.text.contains("\"q\""), "{}", listing.text);
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    // Keys get no refs, and the tab bar wholly under the keyboard is
    // counted under it rather than listed (rn-app-fixes, design D38).
    assert_eq!(snapshot.refs().len(), 3, "{}", snapshot.text);
    assert!(
        snapshot
            .text
            .ends_with("\n(5 more actionable items under the keyboard, close it to reveal)"),
        "{}",
        snapshot.text
    );
}

/// A scope inside the keyboard window lists that part of the keyboard; the
/// unscoped listing still shows only the `- keyboard` line.
#[test]
fn a_scope_inside_the_keyboard_window_lists_its_keys() {
    let screen = Screen::load("login").patched(json!([{"add_window": {
        "id": 9, "kind": "input_method", "layer": 2, "package": "com.google.android.inputmethod.latin",
        "title": "Keyboard", "bounds": [0, 600, 408, 912],
        "root": {"class": "android.widget.FrameLayout", "bounds": [0, 600, 408, 912], "children": [
            {"class": "android.widget.Button", "desc": "q", "bounds": [0, 640, 40, 690], "flags": ["clickable"]}
        ]}
    }}]));
    let target = FakeTarget::new(screen.read());
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    // Element ids are the mirror's own counter: probe for the keyboard's root.
    let scoped = (1..200)
        .map(|id| {
            let mut options = full();
            options.scope = Some(mirror::ElementId(id));
            mirror.snapshot(&options).unwrap().text
        })
        .find(|text| text.contains("\"q\""));
    let text = scoped.expect("no scope lists the keyboard's key");
    assert!(!text.contains("- keyboard"), "{text}");
}

#[test]
fn every_interactive_line_carries_a_ref() {
    let (_, mut mirror) = mirror_on("grid");
    let snapshot = mirror.snapshot(&interactive()).unwrap();
    assert_eq!(snapshot.elements.len(), 505, "500 cells and 5 tabs");
    for line in snapshot.text.lines() {
        assert!(line.contains("ref=e"), "{line}");
    }
    assert!(
        snapshot
            .text
            .starts_with("- button \"Cell 1\" [id=cell-1, ref=e1]\n"),
        "{}",
        &snapshot.text[..80]
    );
    let listing = mirror.snapshot(&full()).unwrap();
    assert!(
        listing
            .text
            .starts_with("- text \"500 elements\" [id=big-count]\n")
    );
}

#[test]
fn acting_on_a_row_scrolled_out_of_view_fails_with_its_code() {
    let list = |scrolled: i64| {
        Screen::from_json(json!({
            "backend": {"name": "android-agent"},
            "scale": 2.625,
            "windows": [{
                "id": 1, "kind": "application", "layer": 1, "bounds": [0, 0, 408, 912], "flags": ["active"],
                "root": {"class": "android.widget.FrameLayout", "bounds": [0, 0, 408, 912], "children": [
                    {"class": "android.widget.ScrollView", "bounds": [0, 72, 408, 840], "flags": ["scrollable"], "children": [
                        {"repeat": [1, 19], "viewport": [0, 72, 408, 840],
                         "layout": {"rows": {"left": 0, "top": 72, "right": 408, "height": 48}, "offset": [0, -scrolled]},
                         "node": {"class": "android.view.ViewGroup", "id": "row-{n}", "desc": "Row {n}", "flags": ["clickable"]}}
                    ]}
                ]}
            }]
        }))
    };
    let target = FakeTarget::new(list(0).read());
    target.at(ms(100), Step::Show(list(48).read()));
    target.at(
        ms(100),
        Step::Event(EventPayload::Tree(TreeChange {
            change: TreeChangeKind::SCROLL,
            window: 1,
            path: vec![0],
        })),
    );
    let mut mirror = Mirror::new(target.backend(), MirrorConfig::default());
    let before = mirror.snapshot(&interactive()).unwrap();
    let first = before.by_identifier("row-1").unwrap().reference.unwrap();
    mirror.run_until(target.instant(ms(200))).unwrap();
    let after = mirror.snapshot(&interactive()).unwrap();
    assert!(
        after
            .text
            .starts_with("(1 more actionable item above, scroll up to reveal)\n")
    );
    let error = mirror
        .act(&Action::Tap {
            target: Target::Ref(first),
            hold: None,
        })
        .unwrap_err();
    assert_eq!(error.code(), code::ELEMENT_OFFSCREEN);
    assert!(matches!(error, MirrorError::Offscreen { .. }));
    assert!(target.inputs().is_empty());
}
