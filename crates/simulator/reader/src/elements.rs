//! The tree both read paths produce, and its conversion into the protocol's
//! snapshot payload (`crates/protocol`, `snapshot.rs`).
//!
//! The in-guest reader fills [`Element`]s from the runtime's snapshot
//! dictionaries; the host translator fills them from `AXPTranslator`'s
//! elements; the iOS device's runner (`agent-ios`) fills them from XCTest's
//! snapshot, which names no platform class and no scroll area.
//! [`snapshot`] then turns one read into windows and nodes the way
//! the mirror reads them (see `mirror::backend`):
//!
//! - `class` is the `XCUIElementType` name, such as `XCUIElementTypeButton`,
//!   or the platform class for elements whose type says nothing (`Other`,
//!   `Group`), so that an alert controller (`_UIAlertControllerPhoneTVMacView`)
//!   can be recognized. The application element and windows use their type
//!   names; a static text with the header trait is named `Heading`.
//! - `desc` is the label, or a text field's placeholder when it has no label;
//!   `text` is the value, except an empty field's value, which repeats its
//!   placeholder, and a switch's, which becomes the `checked` flag.
//! - `res_id` is the accessibility identifier.
//! - Bounds are physical pixels: frames in points times the screen scale.
//! - Flags come from the type and the UIAccessibilityTraits bits; iOS reports
//!   no visibility, so `visible` means the frame overlaps the screen. No
//!   attribute reports a view the app marks modal either; `modal` marks the
//!   views a read honouring modal views kept where it left their siblings
//!   out ([`mark_modal`], task 10.22).
//! - `scroll` comes from a scroll view's [`ScrollArea`]: whether content lies
//!   beyond the visible frame toward the start and the end of each axis,
//!   and which part of the content the visible frame shows, in percent. The
//!   runtime reports no items, so no range counts them.
//!
//! One read is one process, the one that owns the foreground: its
//! application element becomes a window whose id is the process id, and the
//! keyboard window inside it (`UIRemoteKeyboardWindow`) a separate input
//! method window, which the mirror collapses to one line. The keys come in
//! the application's own read: agent-device lists that window as an
//! Application because iOS 26.5 gives every window automation type 2. A
//! child moved to a window of its own still counts as delivered, so moving
//! it cuts nothing. The keyboard's window spans the screen and lets touches
//! through outside what it draws, so its bounds are what it draws: the host
//! view of its input views, which on iOS 26.5 runs from the prediction bar
//! above the `Keyboard` element down through the dock to the bottom of the
//! screen (539 to 874 points on an iPhone 17), or none when it draws
//! nothing, as while a hardware keyboard serves the field in focus and iOS
//! keeps the host view below the screen (rn-app-fixes, design D52). The
//! mirror cuts an element's visible bounds by that window (task 10.21). The
//! text effects window UIKit keeps beside the application's own, which
//! holds the edit menu, spans the screen and lets touches through outside
//! what it draws too; it stays in the application's tree, after the
//! application's window, its bounds what it draws: the edit menu's list
//! while the menu is up, none while it draws nothing a user reads, so it
//! covers no more than that (rn-app-fixes, design D55). The window
//! metadata of protocol task 3.6:
//!
//! - `emits_events` is `Some(false)` on every window: the Simulator sends no
//!   change events (spikes S3 and S4), so the mirror reads its windows again
//!   after each action and on a poll.
//! - `owner` names the process on every window of system UI, such as
//!   `SpringBoard` under a permission alert, and is absent on an
//!   application's.
//! - An application's alert on screen moves, with the view that presents it
//!   (the child of the alert's window that holds it), to a window of its
//!   own above the application's, marked `modal`: the mirror then covers the
//!   application's window, which keeps what the alert covers. System UI
//!   keeps its alerts in its window, which is not modal: the read holds no
//!   application window for them to cover, and the mirror cuts the rest of
//!   the window by the alert's class.
//! - So does a sheet that blocks the screen: a transition view that is the
//!   last child of an application's window, holding a dimming view that
//!   spans it and takes touches (UIKit's rule, and agent-device's), with the
//!   sheet beside it. A dimming view that lets touches through, at an
//!   undimmed detent, or whose answer the runtime does not give, blocks
//!   nothing, and the sheet stays in the application's window.
//! - Windows are listed and their nodes numbered top-most first: the
//!   keyboard, the alert, the sheet, then the process's own window, so a
//!   node limit cuts the windows behind first.

use protocol::message::SnapshotParams;
use protocol::snapshot::{
    Bounds, MAX_NODE_DEPTH, Node, NodeFlags, Scroll, ScrollAxis, ScrollFlags, ScrollPosition,
    ScrollRange, ScrollUnit, Snapshot, Truncation, Window, WindowFlags, WindowType,
};

/// UIAccessibilityTraits bits the conversion reads.
pub mod traits {
    pub const BUTTON: u64 = 1 << 0;
    pub const LINK: u64 = 1 << 1;
    pub const SELECTED: u64 = 1 << 3;
    pub const NOT_ENABLED: u64 = 1 << 8;
    pub const HEADER: u64 = 1 << 16;
    /// Private: the element is being edited, so it holds keyboard focus. Set
    /// on the focused text field and on no other element on iOS 26.5.
    pub const IS_EDITING: u64 = 1 << 21;
}

/// `XCUIElementType` values the conversion treats specially.
pub mod types {
    pub const ANY: u64 = 0;
    pub const OTHER: u64 = 1;
    /// What iOS 26.5 reports for a `UIWindow`, where XCTest's enum says
    /// Application (spike S4).
    pub const RUNTIME_WINDOW: u64 = 2;
    pub const GROUP: u64 = 3;
    pub const TOOLBAR: u64 = 24;
    pub const TABLE: u64 = 26;
    pub const COLLECTION_VIEW: u64 = 32;
    pub const SWITCH: u64 = 40;
    pub const TOGGLE: u64 = 41;
    pub const SEARCH_FIELD: u64 = 45;
    pub const SCROLL_VIEW: u64 = 46;
    pub const STATIC_TEXT: u64 = 48;
    pub const TEXT_FIELD: u64 = 49;
    pub const SECURE_TEXT_FIELD: u64 = 50;
    pub const TEXT_VIEW: u64 = 52;
}

/// The prefix of every type-derived class name.
pub const XCUI_PREFIX: &str = "XCUIElementType";

/// The platform class of the window that holds the keyboard.
pub const KEYBOARD_WINDOW_CLASS: &str = "UIRemoteKeyboardWindow";

/// The platform class of the window UIKit keeps beside an application's own
/// for its text effects: the edit menu, a field's input accessory views and
/// the keyboard's placeholder, as the reader read it on iOS 26.5. The
/// keyboard's window is one of its kind and leaves the application's tree
/// for a window of its own.
pub const TEXT_EFFECTS_WINDOW_CLASS: &str = "UITextEffectsWindow";

/// Set in a keyboard window's id, which is otherwise its process id.
pub const KEYBOARD_WINDOW: u32 = 1 << 31;

/// Set in the id of the window an in-app alert moves to, which is otherwise
/// its process id.
pub const ALERT_WINDOW: u32 = 1 << 30;

/// Set in the id of the window a sheet that blocks the screen moves to,
/// which is otherwise its process id.
pub const SHEET_WINDOW: u32 = 1 << 29;

/// The class of the view UIKit presents a view controller in, a later
/// sibling of the one it presents from.
pub const PRESENTATION_CLASS: &str = "UITransitionView";

/// The class of the view UIKit dims what a sheet covers with. It spans three
/// screens and, while it takes touches, keeps them from what it covers.
pub const DIMMING_CLASS: &str = "UIDimmingView";

/// The view UIKit floats a navigation controller's bars in, spanning the
/// view it floats them over. iOS 26.5 leaves it untyped and types the bar
/// inside it, at the bar's frame; iOS 27.0 types the container itself a
/// toolbar named Toolbar ([`bound_floating_bars`]).
pub const FLOATING_BAR_CLASS: &str = "_UIFloatingBarContainerView";

/// The classes of the containers UIKit draws an alert controller in, which
/// the runtime types as groups (spike S4), and XCTest's name for an alert.
pub const ALERT_CLASSES: [&str; 4] = [
    "_UIAlertControllerPhoneTVMacView",
    "_UIAlertControllerView",
    "UIAlertControllerView",
    "XCUIElementTypeAlert",
];

/// The bundle identifier of SpringBoard, which owns the home screen and
/// system alerts.
pub const SPRINGBOARD: &str = "com.apple.springboard";

/// One accessibility element as a read path found it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    /// The runtime's automation type: an `XCUIElementType` value for
    /// controls, 0 for views without one, 1 for the application element and
    /// 2 for a window on iOS 26.5.
    pub automation_type: Option<u64>,
    /// The platform class (`XC_kAXXCAttributeElementType`), such as
    /// `UITextField` or `SwiftUI.AccessibilityNode`.
    pub class: Option<String>,
    pub label: Option<String>,
    pub identifier: Option<String>,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    /// UIAccessibilityTraits bits.
    pub traits: u64,
    /// `[x, y, width, height]` in points.
    pub frame: Option<[f64; 4]>,
    /// How many children the accessibility server said the element has,
    /// when it said; more than `children` holds means some were withheld.
    pub children_count: Option<u64>,
    pub children: Vec<Element>,
    /// Where a scroll view's viewport is in its content, as the runtime
    /// reports it; absent on other elements.
    pub scroll_area: Option<ScrollArea>,
    /// Whether the element takes touches
    /// (`XC_kAXXCAttributeIsUserInteractionEnabled`), read for dimming views
    /// alone: it tells a sheet that blocks the screen from one resting at an
    /// undimmed detent. Absent when not read.
    pub user_interaction: Option<bool>,
    /// The element is a view the app marks modal (`accessibilityViewIsModal`),
    /// as [`mark_modal`] finds it; no attribute reports it.
    pub modal: bool,
}

/// What the runtime reports about a scroll view's viewport: where the edges
/// of the element's frame fall in its content along each axis, as fractions
/// of the content's length (`XC_kAXXCAttributeVisibleVerticalScrollArea`
/// and `XC_kAXXCAttributeVisibleHorizontalScrollArea`, points whose x is the
/// start and y the end), and the part of the frame that shows content
/// (`XC_kAXXCAttributeVisibleFrame`), which leaves out the insets UIKit
/// keeps under bars.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollArea {
    /// The frame's top and bottom, as fractions of the content's height.
    pub vertical: Option<[f64; 2]>,
    /// The frame's left and right, as fractions of the content's width.
    pub horizontal: Option<[f64; 2]>,
    /// `[x, y, width, height]` in points.
    pub visible_frame: Option<[f64; 4]>,
}

/// The process whose tree was read: the one that owns the foreground.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owner {
    pub pid: i32,
    pub bundle_id: Option<String>,
    /// The process's name: its bundle's display name or name, else its
    /// executable's. It titles the window when the application element has
    /// no label, and system UI names itself by it as its windows' owner.
    pub name: String,
    /// System UI, such as SpringBoard, rather than an application.
    pub system: bool,
}

/// How much of the tree to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Deepest level to read below the application element.
    pub max_depth: u32,
    /// Most nodes to read.
    pub max_nodes: u32,
}

impl Default for Limits {
    /// Agent-device's bounds, which S4 used: 64 levels and 10,000 nodes.
    fn default() -> Limits {
        Limits {
            max_depth: 64,
            max_nodes: 10_000,
        }
    }
}

impl Limits {
    /// The request's bounds, the defaults where it sets none, capped at the
    /// depth the protocol decodes.
    pub fn from_params(params: &SnapshotParams) -> Limits {
        let defaults = Limits::default();
        Limits {
            max_depth: params
                .max_depth
                .unwrap_or(defaults.max_depth)
                .min(MAX_NODE_DEPTH as u32),
            max_nodes: params.max_nodes.unwrap_or(defaults.max_nodes).max(1),
        }
    }
}

/// One read, ready to convert.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub owner: Owner,
    /// The application element.
    pub root: Element,
    /// Physical pixels per point.
    pub scale: f64,
    pub limits: Limits,
    /// The read path had to ask for fewer levels than `limits` allows.
    pub depth_cut: bool,
}

/// Turns a read into the protocol's snapshot payload.
pub fn snapshot(read: &Read) -> Snapshot {
    let mut builder = Builder {
        strings: Vec::new(),
        next_id: 1,
        count: 0,
        truncated: Truncation::EMPTY,
        limits: read.limits,
        scale: read.scale,
        screen: read.root.frame.filter(|f| f[2] > 0.0 && f[3] > 0.0),
    };
    if read.depth_cut {
        builder.truncated |= Truncation::DEPTH;
    }
    let package = read
        .owner
        .bundle_id
        .as_deref()
        .map(|bundle| builder.string(bundle));
    let owner = system_name(&read.owner).map(|name| builder.string(name));
    let pid = read.owner.pid as u32;

    // A floating bar container typed a toolbar is bounded by what it draws,
    // before the alert and the sheet leave the tree with the containers
    // they hold.
    let mut app = read.root.clone();
    bound_floating_bars(&mut app, builder.screen);
    // The keyboard window leaves the application's tree for its own window.
    let mut keyboards = Vec::new();
    while let Some(index) = app.children.iter().position(is_keyboard_window) {
        keyboards.push(take_child(&mut app, index));
    }
    // So does an application's alert, and then a sheet that blocks the
    // screen, each for a modal window.
    let alert = if read.owner.system {
        None
    } else {
        take_alert(&mut app, builder.screen)
    };
    let sheet = if read.owner.system {
        None
    } else {
        take_sheet(&mut app, builder.screen)
    };
    // The text effects window spans the screen and lets touches through
    // outside what it draws, as the keyboard's does: its bounds are what it
    // draws (rn-app-fixes, design D55).
    for window in app
        .children
        .iter_mut()
        .filter(|w| is_text_effects_window(w))
    {
        window.frame = drawn_area(window, builder.screen, shows);
    }

    let title = present(&app.label)
        .map(str::to_owned)
        .or_else(|| (!read.owner.name.is_empty()).then(|| read.owner.name.clone()));
    let mut windows = Vec::new();
    let sheet_layer = 1;
    let alert_layer = sheet_layer + i32::from(sheet.is_some());
    let keyboard_layer = alert_layer + i32::from(alert.is_some());
    for keyboard in &keyboards {
        let root = builder.node(keyboard, 1);
        windows.push(Window {
            id: pid | KEYBOARD_WINDOW,
            kind: WindowType::INPUT_METHOD,
            layer: keyboard_layer,
            package,
            title: None,
            bounds: builder.bounds(keyboard_area(keyboard, builder.screen)),
            flags: WindowFlags::EMPTY,
            root,
            emits_events: Some(false),
            owner,
            modal: false,
        });
    }
    if let Some(alert) = &alert {
        let root = builder.node(&alert.view, alert.level);
        windows.push(Window {
            id: pid | ALERT_WINDOW,
            kind: WindowType::APPLICATION,
            layer: alert_layer,
            package,
            title: alert.title.clone(),
            bounds: builder.bounds(alert.view.frame),
            flags: WindowFlags::ACTIVE | WindowFlags::FOCUSED,
            root,
            emits_events: Some(false),
            owner,
            modal: true,
        });
    }
    if let Some(sheet) = &sheet {
        let root = builder.node(&sheet.view, sheet.level);
        windows.push(Window {
            id: pid | SHEET_WINDOW,
            kind: WindowType::APPLICATION,
            layer: sheet_layer,
            package,
            title: sheet.title.clone(),
            bounds: builder.bounds(sheet.view.frame),
            flags: if alert.is_some() {
                WindowFlags::EMPTY
            } else {
                WindowFlags::ACTIVE | WindowFlags::FOCUSED
            },
            root,
            emits_events: Some(false),
            owner,
            modal: true,
        });
    }
    let app_root = builder.node(&app, 0);
    windows.push(Window {
        id: pid,
        kind: if read.owner.system {
            WindowType::SYSTEM
        } else {
            WindowType::APPLICATION
        },
        layer: 0,
        package,
        title,
        bounds: builder.bounds(app.frame),
        flags: if alert.is_some() || sheet.is_some() {
            WindowFlags::EMPTY
        } else {
            WindowFlags::ACTIVE | WindowFlags::FOCUSED
        },
        root: app_root,
        emits_events: Some(false),
        owner,
        modal: false,
    });
    Snapshot {
        strings: builder.strings,
        windows,
        node_count: builder.count,
        truncated: builder.truncated,
        seq: 0,
    }
}

fn is_keyboard_window(element: &Element) -> bool {
    element.class.as_deref() == Some(KEYBOARD_WINDOW_CLASS)
}

fn is_text_effects_window(element: &Element) -> bool {
    element.class.as_deref() == Some(TEXT_EFFECTS_WINDOW_CLASS)
}

/// Whether `element` or one of its descendants shows something a user reads:
/// a label or a value.
fn shows(element: &Element) -> bool {
    present(&element.label).is_some()
        || present(&element.value).is_some()
        || element.children.iter().any(shows)
}

/// Less than this, in points, between two edges counts as none.
const EDGE_SLACK: f64 = 0.5;

/// The part of the screen a keyboard window covers, in points: the union of
/// its outermost descendants on screen that do not span it, clipped to it.
/// The window and the input set container inside it span the screen and let
/// touches through; below them the host view holds what the keyboard draws
/// (on iOS 26.5 the prediction bar, the keys and the dock, from 539 points
/// down on an iPhone 17), and a descent stops there, before the views of
/// the prediction bar that reach beyond the screen. A descendant with an
/// area wholly off the screen draws nothing there, nor does what it holds:
/// while a hardware keyboard serves the field in focus, iOS keeps the host
/// view below the screen, and a wrapper of its prediction bar reaches 600
/// points above it onto the screen (rn-app-fixes, design D52), so the window
/// covers what the host view keeps on screen, the strip of a keyboard
/// toolbar, if any. `None` when the window shows nothing.
fn keyboard_area(window: &Element, screen: Option<[f64; 4]>) -> Option<[f64; 4]> {
    drawn_area(window, screen, |_| true)
}

/// The part of the screen `window` draws on, in points: the union of its
/// outermost descendants on screen that do not span it and that `draws`
/// keeps, clipped to it, a descent stopping at each, as the keyboard's
/// window is bounded ([`keyboard_area`]). A descendant with an area wholly
/// off the screen draws nothing there, nor does what it holds. The text
/// effects window keeps those that show something a user reads
/// ([`shows`]): with iOS's edit menu up, its gesture view and the menu's
/// container span the screen and the keyboard's placeholder in it holds
/// the keyboard's place, from 539 points down on an iPhone 17, drawing
/// nothing, so the window draws the menu's list alone (rn-app-fixes,
/// design D55). `None` when the window draws nothing.
fn drawn_area(
    window: &Element,
    screen: Option<[f64; 4]>,
    draws: fn(&Element) -> bool,
) -> Option<[f64; 4]> {
    fn collect(
        element: &Element,
        within: [f64; 4],
        draws: fn(&Element) -> bool,
        area: &mut Option<[f64; 4]>,
    ) {
        for child in &element.children {
            match child
                .frame
                .map(|frame| (frame, intersection(frame, within)))
            {
                Some((_, Some(shown))) if !spans(shown, within) => {
                    if draws(child) {
                        *area = Some(area.map_or(shown, |area| union(area, shown)));
                    }
                }
                Some(([_, _, width, height], None)) if width > 0.0 && height > 0.0 => {}
                _ => collect(child, within, draws, area),
            }
        }
    }
    let within = window
        .frame
        .filter(|[_, _, width, height]| *width > 0.0 && *height > 0.0)
        .or(screen)?;
    let mut area = None;
    collect(window, within, draws, &mut area);
    area
}

/// Bounds each floating bar container in `element` that is typed a toolbar
/// by what it draws ([`floating_bar_area`]). iOS 27.0 types UIKit's
/// container ([`FLOATING_BAR_CLASS`]) a toolbar named Toolbar, with the
/// frame of the view it floats the bars over, the screen or a sheet's
/// content. The mirror cuts what lies under a toolbar's bounds out of view,
/// so with that frame it would take all of that content for covered, and
/// the buttons of a navigation bar listed before an empty container too:
/// on CI's iOS 27.0 Simulator the listings of Settings' list, Calendar's
/// New Event form and the SwiftUI fixture's List held none of their rows
/// (design D9d of `pass-4-fixes`). iOS 26.5 leaves the container untyped,
/// which keeps its frame.
fn bound_floating_bars(element: &mut Element, screen: Option<[f64; 4]>) {
    if element.automation_type == Some(types::TOOLBAR)
        && element.class.as_deref() == Some(FLOATING_BAR_CLASS)
    {
        element.frame = floating_bar_area(element, screen);
    }
    for child in &mut element.children {
        bound_floating_bars(child, screen);
    }
}

/// The part of the screen a floating bar container draws on, in points: the
/// union of its outermost descendants on screen that are narrower and
/// shorter than it, clipped to it, a descent passing through those that
/// span it along an axis and those without an area. Below the container,
/// a hosting view of its frame and SwiftUI's views spanning it from the
/// status bar down, then one without an area, hold the glass views the
/// bars draw: on Calendar under iOS 27.0, Today's from 28 to 107 points
/// across and Calendars' and Inbox's from 264 to 374, both 798 to 846
/// down on an iPhone 17. A descendant wholly off the screen draws nothing
/// there, nor does what it holds. `None` when the container draws nothing,
/// as an empty one, whose hosting view holds nothing, does.
fn floating_bar_area(container: &Element, screen: Option<[f64; 4]>) -> Option<[f64; 4]> {
    fn collect(element: &Element, within: [f64; 4], area: &mut Option<[f64; 4]>) {
        for child in &element.children {
            match child
                .frame
                .map(|frame| (frame, intersection(frame, within)))
            {
                Some((_, Some(shown)))
                    if shown[2] < within[2] - EDGE_SLACK && shown[3] < within[3] - EDGE_SLACK =>
                {
                    *area = Some(area.map_or(shown, |area| union(area, shown)));
                }
                Some(([_, _, width, height], None)) if width > 0.0 && height > 0.0 => {}
                _ => collect(child, within, area),
            }
        }
    }
    let frame = container
        .frame
        .filter(|[_, _, width, height]| *width > 0.0 && *height > 0.0)
        .or(screen)?;
    let within = match screen {
        Some(screen) => intersection(frame, screen)?,
        None => frame,
    };
    let mut area = None;
    collect(container, within, &mut area);
    area
}

/// The part of `frame` inside `within`, when it has an area.
fn intersection(frame: [f64; 4], within: [f64; 4]) -> Option<[f64; 4]> {
    let left = frame[0].max(within[0]);
    let top = frame[1].max(within[1]);
    let right = (frame[0] + frame[2]).min(within[0] + within[2]);
    let bottom = (frame[1] + frame[3]).min(within[1] + within[3]);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

/// Whether `frame` covers all of `within`, to within [`EDGE_SLACK`].
fn spans(frame: [f64; 4], within: [f64; 4]) -> bool {
    frame[0] <= within[0] + EDGE_SLACK
        && frame[1] <= within[1] + EDGE_SLACK
        && frame[0] + frame[2] >= within[0] + within[2] - EDGE_SLACK
        && frame[1] + frame[3] >= within[1] + within[3] - EDGE_SLACK
}

/// The smallest frame that holds both.
fn union(one: [f64; 4], other: [f64; 4]) -> [f64; 4] {
    let left = one[0].min(other[0]);
    let top = one[1].min(other[1]);
    let right = (one[0] + one[2]).max(other[0] + other[2]);
    let bottom = (one[1] + one[3]).max(other[1] + other[3]);
    [left, top, right - left, bottom - top]
}

/// The name system UI goes by as the owner of its windows: the process's
/// name, else its bundle identifier. `None` for an application.
fn system_name(owner: &Owner) -> Option<&str> {
    if !owner.system {
        return None;
    }
    Some(owner.name.as_str())
        .filter(|name| !name.is_empty())
        .or(owner.bundle_id.as_deref())
}

/// Removes child `index` of `parent` for a window of its own. The child
/// still counts as delivered, so the child count the runtime reported for
/// `parent` drops with it and the move reads as no cut.
fn take_child(parent: &mut Element, index: usize) -> Element {
    let child = parent.children.remove(index);
    if let Some(count) = &mut parent.children_count {
        *count = count.saturating_sub(1);
    }
    child
}

/// An application's alert or sheet, taken out of its tree for a window of
/// its own.
struct Presentation {
    /// The view that presents it: for an alert, the child of the alert's
    /// window that holds it, or the alert itself when it sits right in a
    /// window; for a sheet, its transition view.
    view: Element,
    /// How many levels below the application element `view` sat.
    level: u32,
    /// An alert's title, its container's label; a sheet's, its navigation
    /// bar's identifier or its first heading.
    title: Option<String>,
}

/// Takes the last alert on screen, in pre-order (the one in front), out of
/// the application's tree `app`, with the view that presents it.
fn take_alert(app: &mut Element, screen: Option<[f64; 4]>) -> Option<Presentation> {
    fn find(
        element: &Element,
        level: u32,
        screen: Option<[f64; 4]>,
        path: &mut Vec<usize>,
        found: &mut Option<(Vec<usize>, Option<String>)>,
    ) {
        if level > 0
            && on_screen(element.frame, screen)
            && ALERT_CLASSES.contains(&class_name(level, element).as_str())
        {
            *found = Some((path.clone(), present(&element.label).map(str::to_owned)));
        }
        for (index, child) in element.children.iter().enumerate() {
            path.push(index);
            find(child, level + 1, screen, path, found);
            path.pop();
        }
    }
    let mut found = None;
    find(app, 0, screen, &mut Vec::new(), &mut found);
    let (path, title) = found?;
    // The path leads from the application through the alert's window to
    // the alert; the view two levels down presents it.
    let depth = path.len().min(2);
    let mut parent = app;
    for &index in &path[..depth - 1] {
        parent = &mut parent.children[index];
    }
    let view = take_child(parent, path[depth - 1]);
    Some(Presentation {
        view,
        level: depth as u32,
        title,
    })
}

/// Takes the top-most sheet that blocks the screen out of the application's
/// tree `app`: the last child of one of its windows that [`blocks`], in the
/// top-most window that has one.
fn take_sheet(app: &mut Element, screen: Option<[f64; 4]>) -> Option<Presentation> {
    let window = (0..app.children.len()).rev().find(|&index| {
        app.children[index]
            .children
            .last()
            .is_some_and(|view| blocks(view, screen))
    })?;
    let window = &mut app.children[window];
    let view = take_child(window, window.children.len() - 1);
    let title = sheet_title(&view);
    Some(Presentation {
        view,
        level: 2,
        title,
    })
}

/// Whether `view` presents a sheet that keeps touches from what lies below
/// it: a transition view on screen holding, beside the sheet, a dimming
/// view that spans it and takes touches.
fn blocks(view: &Element, screen: Option<[f64; 4]>) -> bool {
    let spans = |dimming: &Element| match (dimming.frame, view.frame.or(screen)) {
        (Some([x, y, width, height]), Some([vx, vy, vw, vh])) => {
            x <= vx && y <= vy && x + width >= vx + vw && y + height >= vy + vh
        }
        _ => false,
    };
    view.class.as_deref() == Some(PRESENTATION_CLASS)
        && on_screen(view.frame, screen)
        && view.children.len() >= 2
        && view.children.iter().any(|child| {
            child.class.as_deref() == Some(DIMMING_CLASS)
                && child.user_interaction == Some(true)
                && spans(child)
        })
}

/// A sheet's title: the identifier of its first navigation bar, which UIKit
/// names after the title, else its first heading.
fn sheet_title(view: &Element) -> Option<String> {
    fn find(element: &Element, wanted: &impl Fn(&Element) -> Option<String>) -> Option<String> {
        wanted(element).or_else(|| {
            element
                .children
                .iter()
                .find_map(|child| find(child, wanted))
        })
    }
    let navigation_bar = xcui_element_type("NavigationBar");
    find(view, &|element| {
        (element.automation_type == navigation_bar)
            .then(|| present(&element.identifier).map(str::to_owned))
            .flatten()
    })
    .or_else(|| {
        find(view, &|element| {
            (element.automation_type == Some(types::STATIC_TEXT)
                && element.traits & traits::HEADER != 0)
                .then(|| present(&element.label).map(str::to_owned))
                .flatten()
        })
    })
}

/// Whether a read made with modal views honoured (the snapshot option
/// `snapshotKeyHonorModalViews`, which XCTest's queries use) left children
/// out for a view the app marks modal: some element delivered some of its
/// children, but fewer than it counted. The app replaces a view's children
/// with its modal one, so the element is the modal view's parent. A read the
/// node budget cut says nothing, and an element at the depth limit comes
/// without any of its children.
pub fn pruned(root: &Element, limits: &Limits) -> bool {
    fn short(element: &Element) -> bool {
        let delivered = element.children.len() as u64;
        (delivered > 0
            && element
                .children_count
                .is_some_and(|count| count > delivered))
            || element.children.iter().any(short)
    }
    fn size(element: &Element) -> u64 {
        1 + element.children.iter().map(size).sum::<u64>()
    }
    size(root) <= u64::from(limits.max_nodes) && short(root)
}

/// Marks, in the read `whole`, the views the app marks modal, from a read of
/// the same screen made with modal views honoured, `honoured`: where an
/// element of `honoured` delivered fewer children than it counted, those it
/// kept are modal. The reads are walked together; a kept child is the child
/// of `whole` of the same class, type, identifier and label that holds the
/// same, else that has the same frame, as the app may move it between the
/// reads. Where the reads disagree nothing is marked.
pub fn mark_modal(whole: &mut Element, honoured: &Element) {
    let kept = &honoured.children;
    let delivered = kept.len() as u64;
    if delivered > 0
        && honoured
            .children_count
            .is_some_and(|count| count > delivered)
    {
        let mut taken = vec![false; whole.children.len()];
        for child in kept {
            let Some(index) = counterpart(&whole.children, &taken, child) else {
                continue;
            };
            taken[index] = true;
            whole.children[index].modal = true;
            mark_modal(&mut whole.children[index], child);
        }
        return;
    }
    if whole.children.len() != kept.len() {
        return;
    }
    for (mine, theirs) in whole.children.iter_mut().zip(kept) {
        if same(mine, theirs) {
            mark_modal(mine, theirs);
        }
    }
}

/// Whether two elements of two reads name the same view.
fn same(one: &Element, other: &Element) -> bool {
    one.class == other.class
        && one.automation_type == other.automation_type
        && one.identifier == other.identifier
        && one.label == other.label
}

/// Whether two elements of two reads are the same view holding the same.
fn alike(one: &Element, other: &Element) -> bool {
    same(one, other)
        && one.children.len() == other.children.len()
        && one
            .children
            .iter()
            .zip(&other.children)
            .all(|(one, other)| alike(one, other))
}

/// The index of the child of `children`, not yet `taken`, that is `kept`.
fn counterpart(children: &[Element], taken: &[bool], kept: &Element) -> Option<usize> {
    let candidates: Vec<usize> = (0..children.len())
        .filter(|&index| !taken[index] && same(&children[index], kept))
        .collect();
    let only = |matches: &dyn Fn(&Element) -> bool| {
        let found: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&index| matches(&children[index]))
            .collect();
        match found[..] {
            [index] => Some(index),
            _ => None,
        }
    };
    only(&|child| alike(child, kept)).or_else(|| only(&|child| child.frame == kept.frame))
}

/// Whether an element of this automation type is a scroll view: a scroll
/// view, table or collection view, which the reader marks `scrollable` and
/// asks for its scroll area.
pub fn is_scroll_view(automation_type: Option<u64>) -> bool {
    matches!(
        automation_type,
        Some(types::SCROLL_VIEW | types::TABLE | types::COLLECTION_VIEW)
    )
}

/// Less content than this beyond the viewport, in points, does not count:
/// UIKit gives an alert's message 72.33 points of text in a 72-point scroll
/// view.
const SCROLL_SLACK: f64 = 1.0;

/// The scroll semantics of a scroll view at `frame`, in points, whose
/// runtime scroll area is `area`. One that scrolls along one axis names it,
/// the ways it can scroll, and the part of its content the visible frame
/// shows as a percent range; one that scrolls along both names no axis and
/// no range; one whose content fits its visible frame has none.
pub fn scroll(frame: [f64; 4], area: &ScrollArea) -> Option<Scroll> {
    let [x, y, width, height] = frame;
    let [shown_x, shown_y, shown_width, shown_height] = area.visible_frame.unwrap_or(frame);
    let vertical = area
        .vertical
        .and_then(|ends| Reach::along(y, height, shown_y, shown_height, ends));
    let horizontal = area
        .horizontal
        .and_then(|ends| Reach::along(x, width, shown_x, shown_width, ends));
    match (vertical, horizontal) {
        (None, None) => None,
        (Some(reach), None) => Some(reach.semantics(ScrollAxis::VERTICAL)),
        (None, Some(reach)) => Some(reach.semantics(ScrollAxis::HORIZONTAL)),
        (Some(vertical), Some(horizontal)) => Some(Scroll {
            axis: ScrollAxis::UNKNOWN,
            flags: vertical.flags() | horizontal.flags(),
            range: None,
            position: None,
        }),
    }
}

/// How a scroll view's viewport sits in its content along one axis.
struct Reach {
    /// Content lies before the viewport.
    back: bool,
    /// Content lies after it.
    forward: bool,
    /// The first and last percent of the content the viewport shows.
    first: f64,
    last: f64,
}

impl Reach {
    /// Along an axis where the frame starts at `start` and is `length`
    /// long, the visible frame starts at `shown_start` and is `shown_length`
    /// long, and the frame's ends fall at `from` and `to` of the content, as
    /// fractions of its length; `None` when nothing lies beyond the
    /// viewport. The frame's ends include the insets UIKit keeps under bars
    /// (62 and 83 points on the SwiftUI list), so the viewport is the visible
    /// frame.
    fn along(
        start: f64,
        length: f64,
        shown_start: f64,
        shown_length: f64,
        [from, to]: [f64; 2],
    ) -> Option<Reach> {
        let span = to - from;
        if !(length > 0.0 && span > 0.0 && from.is_finite() && span.is_finite()) {
            return None;
        }
        let content = length / span;
        let before = (shown_start - start).clamp(0.0, length);
        let after = (start + length - (shown_start + shown_length)).clamp(0.0, length);
        let first = from * content + before;
        let last = to * content - after;
        let back = first > SCROLL_SLACK;
        let forward = content - last > SCROLL_SLACK;
        (back || forward).then(|| Reach {
            back,
            forward,
            first: first * 100.0 / content,
            last: last * 100.0 / content,
        })
    }

    fn flags(&self) -> ScrollFlags {
        let mut flags = ScrollFlags::EMPTY;
        if self.back {
            flags |= ScrollFlags::BACK;
        }
        if self.forward {
            flags |= ScrollFlags::FORWARD;
        }
        flags
    }

    /// The semantics along `axis`. The position is rounded to whole
    /// percent, but it is 0 only while the viewport shows the start and 100
    /// only while it shows the end, as the flags say.
    fn semantics(&self, axis: ScrollAxis) -> Scroll {
        let first = if self.back {
            let most = if self.forward { 99.0 } else { 100.0 };
            self.first.round().clamp(1.0, most)
        } else {
            0.0
        };
        let last = if self.forward {
            self.last.round().clamp(first, 99.0)
        } else {
            100.0
        };
        Scroll {
            axis,
            flags: self.flags(),
            range: Some(ScrollRange {
                unit: ScrollUnit::PERCENT,
                min: 0,
                max: 100,
            }),
            position: Some(ScrollPosition {
                first: first as i32,
                last: last as i32,
            }),
        }
    }
}

/// Whether a frame, in points, has an area and overlaps the screen, the
/// application element's frame when it has one.
pub(crate) fn on_screen(frame: Option<[f64; 4]>, screen: Option<[f64; 4]>) -> bool {
    let Some([x, y, width, height]) = frame else {
        return false;
    };
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    match screen {
        None => true,
        Some([sx, sy, sw, sh]) => x < sx + sw && x + width > sx && y < sy + sh && y + height > sy,
    }
}

/// The string, unless absent or only whitespace.
fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.trim().is_empty())
}

struct Builder {
    strings: Vec<String>,
    next_id: u32,
    count: u32,
    truncated: Truncation,
    limits: Limits,
    scale: f64,
    /// The application element's frame, for visibility.
    screen: Option<[f64; 4]>,
}

impl Builder {
    fn string(&mut self, value: &str) -> u32 {
        match self.strings.iter().position(|s| s == value) {
            Some(index) => index as u32,
            None => {
                self.strings.push(value.to_owned());
                (self.strings.len() - 1) as u32
            }
        }
    }

    fn bounds(&self, frame: Option<[f64; 4]>) -> Bounds {
        let Some([x, y, width, height]) = frame else {
            return Bounds::default();
        };
        let pixels = |points: f64| (points * self.scale).round() as i32;
        Bounds::new(pixels(x), pixels(y), pixels(x + width), pixels(y + height))
    }

    fn visible(&self, frame: Option<[f64; 4]>) -> bool {
        on_screen(frame, self.screen)
    }

    /// Converts `element`, `level` levels below the application element,
    /// with as many descendants as the limits allow.
    fn node(&mut self, element: &Element, level: u32) -> Option<Node> {
        if self.count >= self.limits.max_nodes {
            self.truncated |= Truncation::NODES;
            return None;
        }
        self.count += 1;
        let id = self.next_id;
        self.next_id += 1;

        let automation_type = element.automation_type;
        let text_input = matches!(
            automation_type,
            Some(
                types::TEXT_FIELD
                    | types::SECURE_TEXT_FIELD
                    | types::SEARCH_FIELD
                    | types::TEXT_VIEW
            )
        );
        let switch = matches!(automation_type, Some(types::SWITCH | types::TOGGLE));
        let placeholder = present(&element.placeholder);
        let value = present(&element.value);
        let class = class_name(level, element);
        let class = self.string(&class);

        let mut flags = NodeFlags::EMPTY;
        if element.traits & traits::NOT_ENABLED == 0 {
            flags |= NodeFlags::ENABLED;
        }
        if self.visible(element.frame) {
            flags |= NodeFlags::VISIBLE;
        }
        if element.traits & traits::SELECTED != 0 {
            flags |= NodeFlags::SELECTED;
        }
        if element.traits & (traits::BUTTON | traits::LINK) != 0 {
            flags |= NodeFlags::CLICKABLE;
        }
        if text_input {
            flags |= NodeFlags::EDITABLE | NodeFlags::FOCUSABLE;
        }
        if automation_type == Some(types::SECURE_TEXT_FIELD) {
            flags |= NodeFlags::PASSWORD;
        }
        if element.traits & traits::IS_EDITING != 0 {
            flags |= NodeFlags::FOCUSED;
        }
        if switch {
            flags |= NodeFlags::CHECKABLE;
            if value == Some("1") {
                flags |= NodeFlags::CHECKED;
            }
        }
        if is_scroll_view(automation_type) {
            flags |= NodeFlags::SCROLLABLE;
        }
        if element.modal {
            flags |= NodeFlags::MODAL;
        }

        let desc = present(&element.label).or(if text_input { placeholder } else { None });
        let repeats_placeholder = |value: &&str| text_input && Some(*value) == placeholder;
        let text = value.filter(|value| !switch && !repeats_placeholder(value));

        let delivered = element.children.len() as u64;
        if element
            .children_count
            .is_some_and(|count| count > delivered)
        {
            self.truncated |= if level >= self.limits.max_depth {
                Truncation::DEPTH
            } else {
                Truncation::NODES
            };
        }
        let mut children = Vec::new();
        if !element.children.is_empty() {
            if level >= self.limits.max_depth {
                self.truncated |= Truncation::DEPTH;
            } else {
                for child in &element.children {
                    match self.node(child, level + 1) {
                        Some(child) => children.push(child),
                        None => break,
                    }
                }
            }
        }
        Some(Node {
            id,
            class,
            res_pkg: None,
            res_id: present(&element.identifier).map(str::to_owned),
            text: text.map(str::to_owned),
            desc: desc.map(str::to_owned),
            bounds: self.bounds(element.frame),
            flags,
            children,
            scroll: element
                .scroll_area
                .as_ref()
                .zip(element.frame)
                .and_then(|(area, frame)| scroll(frame, area)),
        })
    }
}

/// The element tree as the runtime gave it, one line per element, two
/// spaces deeper per level, for diagnosis: each attribute the read keeps,
/// before the conversion names, flags or moves anything.
pub fn outline(root: &Element) -> String {
    fn number(value: f64) -> f64 {
        (value * 100.0).round() / 100.0
    }
    fn line(element: &Element, level: usize, out: &mut String) {
        use std::fmt::Write as _;
        let _ = write!(out, "{:width$}type ", "", width = level * 2);
        match element.automation_type {
            Some(value) => {
                let _ = write!(out, "{value}");
            }
            None => out.push('-'),
        }
        for (name, value) in [
            ("class", &element.class),
            ("id", &element.identifier),
            ("label", &element.label),
            ("value", &element.value),
            ("placeholder", &element.placeholder),
        ] {
            if let Some(value) = value {
                let _ = write!(out, " {name} {value:?}");
            }
        }
        if element.traits != 0 {
            let _ = write!(out, " traits {:#x}", element.traits);
        }
        if let Some([x, y, width, height]) = element.frame {
            let _ = write!(
                out,
                " frame [{}, {}, {}, {}]",
                number(x),
                number(y),
                number(width),
                number(height)
            );
        }
        if element.modal {
            out.push_str(" modal");
        }
        if let Some(takes) = element.user_interaction {
            let _ = write!(out, " interaction {takes}");
        }
        let _ = write!(out, " children {}", element.children.len());
        if let Some(count) = element.children_count {
            let _ = write!(out, " of {count}");
        }
        out.push('\n');
        for child in &element.children {
            line(child, level + 1, out);
        }
    }
    let mut out = String::new();
    line(root, 0, &mut out);
    out
}

/// The class name a node gets: see the module documentation.
pub fn class_name(level: u32, element: &Element) -> String {
    let platform = || {
        element
            .class
            .as_deref()
            .filter(|class| !class.trim().is_empty())
            .map(str::to_owned)
    };
    let name = match (level, element.automation_type) {
        (0, _) => "Application",
        (_, Some(types::RUNTIME_WINDOW)) => "Window",
        (_, None | Some(types::ANY | types::OTHER)) => {
            return platform().unwrap_or_else(|| format!("{XCUI_PREFIX}Other"));
        }
        (_, Some(types::GROUP)) => {
            return platform().unwrap_or_else(|| format!("{XCUI_PREFIX}Group"));
        }
        (_, Some(types::STATIC_TEXT)) if element.traits & traits::HEADER != 0 => "Heading",
        (_, Some(value)) => xcui_element_type_name(value).unwrap_or("Other"),
    };
    format!("{XCUI_PREFIX}{name}")
}

/// The `XCUIElementType` case name for a value, as XCTest names them
/// (`XCUIElementTypeButton` is 9).
pub fn xcui_element_type_name(value: u64) -> Option<&'static str> {
    XCUI_ELEMENT_TYPES
        .get(usize::try_from(value).ok()?)
        .copied()
}

/// The value of an `XCUIElementType` case name.
pub fn xcui_element_type(name: &str) -> Option<u64> {
    XCUI_ELEMENT_TYPES
        .iter()
        .position(|candidate| *candidate == name)
        .map(|index| index as u64)
}

/// `XCUIElementType` from XCTest's `XCUIElementTypes.h`, indexed by value.
const XCUI_ELEMENT_TYPES: [&str; 83] = [
    "Any",
    "Other",
    "Application",
    "Group",
    "Window",
    "Sheet",
    "Drawer",
    "Alert",
    "Dialog",
    "Button",
    "RadioButton",
    "RadioGroup",
    "CheckBox",
    "DisclosureTriangle",
    "PopUpButton",
    "ComboBox",
    "MenuButton",
    "ToolbarButton",
    "Popover",
    "Keyboard",
    "Key",
    "NavigationBar",
    "TabBar",
    "TabGroup",
    "Toolbar",
    "StatusBar",
    "Table",
    "TableRow",
    "TableColumn",
    "Outline",
    "OutlineRow",
    "Browser",
    "CollectionView",
    "Slider",
    "PageIndicator",
    "ProgressIndicator",
    "ActivityIndicator",
    "SegmentedControl",
    "Picker",
    "PickerWheel",
    "Switch",
    "Toggle",
    "Link",
    "Image",
    "Icon",
    "SearchField",
    "ScrollView",
    "ScrollBar",
    "StaticText",
    "TextField",
    "SecureTextField",
    "DatePicker",
    "TextView",
    "Menu",
    "MenuItem",
    "MenuBar",
    "MenuBarItem",
    "Map",
    "WebView",
    "IncrementArrow",
    "DecrementArrow",
    "Timeline",
    "RatingIndicator",
    "ValueIndicator",
    "SplitGroup",
    "Splitter",
    "RelevanceIndicator",
    "ColorWell",
    "HelpTag",
    "Matte",
    "DockItem",
    "Ruler",
    "RulerMarker",
    "Grid",
    "LevelIndicator",
    "Cell",
    "LayoutArea",
    "LayoutItem",
    "Handle",
    "Stepper",
    "Tab",
    "TouchBar",
    "StatusItem",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn element(automation_type: u64, class: &str) -> Element {
        Element {
            automation_type: Some(automation_type),
            class: Some(class.to_owned()),
            frame: Some([0.0, 0.0, 402.0, 874.0]),
            ..Element::default()
        }
    }

    fn with(mut element: Element, edit: impl FnOnce(&mut Element)) -> Element {
        edit(&mut element);
        element
    }

    fn at(element: Element, frame: [f64; 4]) -> Element {
        with(element, |e| e.frame = Some(frame))
    }

    fn owner() -> Owner {
        Owner {
            pid: 4242,
            bundle_id: Some("dev.mobipilot.fixture.swiftui".into()),
            name: "FixtureSwiftUI".into(),
            system: false,
        }
    }

    fn read(root: Element) -> Read {
        Read {
            owner: owner(),
            root,
            scale: 3.0,
            limits: Limits::default(),
            depth_cut: false,
        }
    }

    /// The SwiftUI fixture's Login screen as the reader returned it on iOS
    /// 26.5, containers trimmed: the application, its window, the fields,
    /// the button, the status text and the selected Login tab.
    fn login() -> Element {
        let application = with(
            element(
                1,
                "_TtC7SwiftUIP33_ACC2C5639A7D76F611E170E831FCA49118SwiftUIApplication",
            ),
            |e| e.label = Some("FixtureSwiftUI".into()),
        );
        let username = at(
            with(element(49, "UITextField"), |e| {
                e.identifier = Some("login-username".into());
                e.value = Some("Username".into());
                e.placeholder = Some("Username".into());
                e.traits = 0x22_0004_0000;
            }),
            [16.0, 78.0, 370.0, 34.0],
        );
        let password = at(
            with(element(50, "UITextField"), |e| {
                e.identifier = Some("login-password".into());
                e.value = Some("Password".into());
                e.placeholder = Some("Password".into());
                e.traits = 0x22_0104_0000;
            }),
            [16.0, 128.0, 370.0, 34.0],
        );
        let submit = at(
            with(element(9, "SwiftUI.AccessibilityNode"), |e| {
                e.identifier = Some("login-submit".into());
                e.label = Some("Sign in".into());
                e.traits = 0x2_0000_0001;
            }),
            [16.0, 178.0, 75.33, 34.33],
        );
        let status = at(
            with(element(48, "SwiftUI.AccessibilityNode"), |e| {
                e.identifier = Some("login-status".into());
                e.label = Some("Signed out".into());
                e.traits = 0x2_0000_0040;
            }),
            [16.0, 228.33, 82.33, 20.33],
        );
        let tab = at(
            with(element(9, "_UITabButton"), |e| {
                e.identifier = Some("tab-login".into());
                e.label = Some("Login".into());
                e.traits = 0x2_1000_0009;
            }),
            [25.0, 795.0, 77.0, 54.0],
        );
        let content = with(element(0, "SwiftUI.AccessibilityNode"), |e| {
            e.children = vec![username, password, submit, status]
        });
        let tab_bar = at(
            with(element(22, "UITabBar"), |e| {
                e.label = Some("Tab Bar".into());
                e.children = vec![tab];
            }),
            [0.0, 791.0, 402.0, 83.0],
        );
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![content, tab_bar]
        });
        with(application, |e| e.children = vec![window])
    }

    fn nodes(snapshot: &Snapshot) -> Vec<&Node> {
        fn walk<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
            out.push(node);
            for child in &node.children {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        for window in &snapshot.windows {
            if let Some(root) = &window.root {
                walk(root, &mut out);
            }
        }
        out
    }

    fn by_id<'a>(snapshot: &'a Snapshot, identifier: &str) -> &'a Node {
        nodes(snapshot)
            .into_iter()
            .find(|node| node.res_id.as_deref() == Some(identifier))
            .unwrap_or_else(|| panic!("no node {identifier}"))
    }

    fn class<'a>(snapshot: &'a Snapshot, node: &Node) -> &'a str {
        &snapshot.strings[node.class as usize]
    }

    /// Whether a node of `window` has this identifier, or this label when
    /// the identifier starts with `label:`.
    fn holds(window: &Window, wanted: &str) -> bool {
        fn walk(node: &Node, wanted: &str) -> bool {
            let found = match wanted.strip_prefix("label:") {
                Some(label) => node.desc.as_deref() == Some(label),
                None => node.res_id.as_deref() == Some(wanted),
            };
            found || node.children.iter().any(|child| walk(child, wanted))
        }
        window.root.as_ref().is_some_and(|root| walk(root, wanted))
    }

    fn owner_name<'a>(snapshot: &'a Snapshot, window: &Window) -> Option<&'a str> {
        window
            .owner
            .map(|index| snapshot.strings[index as usize].as_str())
    }

    fn button(class: &str, identifier: Option<&str>, label: &str, frame: [f64; 4]) -> Element {
        at(
            with(element(9, class), |e| {
                e.identifier = identifier.map(str::to_owned);
                e.label = Some(label.into());
                e.traits = traits::BUTTON;
            }),
            frame,
        )
    }

    /// An alert controller's container titled `title` with one button,
    /// which carries `identifier` where the platform allows one.
    fn alert_container(title: &str, action: &str, identifier: Option<&str>) -> Element {
        let action = button(
            "_UIAlertControllerActionView",
            identifier,
            action,
            [57.0, 463.0, 288.0, 48.0],
        );
        at(
            with(element(3, "_UIAlertControllerPhoneTVMacView"), |e| {
                e.label = Some(title.into());
                e.children = vec![action];
            }),
            [41.0, 375.0, 320.0, 152.0],
        )
    }

    /// A presentation's transition view: two dimming views and the alert.
    fn presentation(alert: Element) -> Element {
        with(element(0, "UITransitionView"), |e| {
            e.children = vec![element(0, "UIView"), element(0, "UIView"), alert]
        })
    }

    /// The System screen in a transition view, with its request button.
    fn system_screen() -> Element {
        with(element(0, "UITransitionView"), |e| {
            e.children = vec![button(
                "SwiftUI.AccessibilityNode",
                Some("system-permission"),
                "Request location permission",
                [16.0, 78.0, 238.67, 34.33],
            )]
        })
    }

    /// The SwiftUI fixture's System screen under its in-app alert, as the
    /// reader returned it on iOS 26.5, containers trimmed: the one window
    /// holds the screen in a transition view and the alert, with two
    /// dimming views, in another.
    fn swiftui_alert() -> Element {
        let alert = alert_container("In-app alert", "OK", Some("inapp-alert-ok"));
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![system_screen(), presentation(alert)]
        });
        with(element(1, "SwiftUIApplication"), |e| {
            e.label = Some("FixtureSwiftUI".into());
            e.children = vec![window];
        })
    }

    /// The Expo fixture's System screen under its in-app alert: React
    /// Native presents the alert in a window of its own, next to the empty
    /// view of the controller that presents it, and its button carries no
    /// identifier.
    fn expo_alert() -> Element {
        let screen = with(element(2, "UIWindow"), |e| {
            e.children = vec![system_screen()]
        });
        let presenter = with(element(0, "UITransitionView"), |e| {
            e.children = vec![with(element(0, "UIDropShadowView"), |e| {
                e.children = vec![element(0, "UIView")]
            })]
        });
        let alert = alert_container("In-app alert", "OK", None);
        let alert_window = with(element(2, "UIWindow"), |e| {
            e.children = vec![presenter, presentation(alert)]
        });
        with(element(1, "UIApplication"), |e| {
            e.label = Some("FixtureExpo".into());
            e.children = vec![screen, alert_window];
        })
    }

    /// The keyboard's window with one key.
    fn keyboard() -> Element {
        let key = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.label = Some("q".into())
            }),
            [4.67, 590.0, 39.33, 54.0],
        );
        with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
            e.children = vec![key]
        })
    }

    /// The keyboard's window over Bluesky's search screen, as the reader read
    /// it on iOS 26.5 for task 10.21, keys trimmed to one: the window and its
    /// input set container span the screen, and the host view below them
    /// holds the prediction bar (with a scroll view's wrapper reaching far
    /// beyond the screen), the backdrop, the key plane (the `Keyboard`
    /// element, 583 to 816 points down) and the dock with the globe and
    /// dictation keys, which ends at the bottom of the screen.
    fn bluesky_keyboard() -> Element {
        let predictions = at(
            with(element(0, "TUISystemInputAssistantView"), |e| {
                e.identifier = Some("SystemInputAssistantView".into());
                e.children = vec![at(element(0, "UIView"), [0.0, -61.0, 402.0, 1244.0])];
            }),
            [0.0, 539.0, 402.0, 44.0],
        );
        let backdrop = at(
            element(0, "UIKBInputBackdropView"),
            [0.0, 539.0, 402.0, 335.0],
        );
        let key = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.label = Some("q".into())
            }),
            [4.67, 590.0, 39.33, 54.0],
        );
        let keys = at(
            with(element(19, "UIKeyboardAutomatic"), |e| {
                e.children = vec![key]
            }),
            [0.0, 583.0, 402.0, 233.0],
        );
        let input = at(
            with(element(0, "_UIKBCompatInputView"), |e| {
                e.children = vec![keys]
            }),
            [0.0, 583.0, 402.0, 233.0],
        );
        let globe = button(
            "UIKeyboardDockItemButton",
            None,
            "Next keyboard",
            [8.48, 805.7, 68.09, 68.74],
        );
        let dictation = button(
            "UIKeyboardDockItemButton",
            Some("dictation"),
            "Dictate",
            [325.44, 805.37, 68.09, 68.74],
        );
        let dock = at(
            with(element(0, "UIKeyboardDockView"), |e| {
                e.children = vec![globe, dictation]
            }),
            [0.0, 583.0, 402.0, 291.0],
        );
        let host = at(
            with(element(0, "UIInputSetHostView"), |e| {
                e.children = vec![predictions, backdrop, input, dock]
            }),
            [0.0, 539.0, 402.0, 335.0],
        );
        with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
            e.children = vec![with(element(0, "UIInputSetContainerView"), |e| {
                e.children = vec![host]
            })]
        })
    }

    /// The keyboard's window over the SwiftUI fixture's Login screen while
    /// the Simulator's hardware keyboard is connected, as the reader read it
    /// on iOS 26.5 for task 6.1 of rn-app-fixes, keys trimmed to one: iOS
    /// draws no keys, the host view lying below the screen from 874 points
    /// down, yet a wrapper around the prediction bar's scroll view reaches
    /// 600 points above the bar, from 274 points down, onto the screen.
    fn hardware_keyboard() -> Element {
        let wrapper = at(
            with(element(0, "UIView"), |e| {
                e.children = vec![at(element(46, "UIScrollView"), [0.0, 874.0, 402.0, 44.0])];
            }),
            [0.0, 274.0, 402.0, 1244.0],
        );
        let page = at(
            with(element(0, "TUISystemInputAssistantPageView"), |e| {
                e.identifier = Some("CenterPageView".into());
                e.children = vec![wrapper];
            }),
            [0.0, 874.0, 402.0, 44.0],
        );
        let predictions = at(
            with(element(0, "TUISystemInputAssistantView"), |e| {
                e.identifier = Some("SystemInputAssistantView".into());
                e.children = vec![at(
                    with(element(0, "UIView"), |e| e.children = vec![page]),
                    [0.0, 874.0, 402.0, 78.0],
                )];
            }),
            [0.0, 874.0, 402.0, 78.0],
        );
        let backdrop = at(
            element(0, "UIKBInputBackdropView"),
            [0.0, 874.0, 402.0, 311.0],
        );
        let key = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.label = Some("q".into())
            }),
            [4.67, 959.0, 39.33, 54.0],
        );
        let keys = at(
            with(element(19, "UIKeyboardAutomatic"), |e| {
                e.children = vec![key]
            }),
            [0.0, 952.0, 402.0, 233.0],
        );
        let input = at(
            with(element(0, "_UIKBCompatInputView"), |e| {
                e.children = vec![keys]
            }),
            [0.0, 952.0, 402.0, 233.0],
        );
        let host = at(
            with(element(0, "UIInputSetHostView"), |e| {
                e.children = vec![predictions, backdrop, input]
            }),
            [0.0, 874.0, 402.0, 311.0],
        );
        with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
            e.children = vec![with(element(0, "UIInputSetContainerView"), |e| {
                e.children = vec![host]
            })]
        })
    }

    /// The keyboard's window over a number pad field with a keyboard
    /// toolbar while the hardware keyboard is connected, as the reader read
    /// it for task 6.1 of rn-app-fixes on a throwaway screen, keys trimmed
    /// to one: the host view keeps the strip at the bottom of the screen
    /// where the app draws the toolbar, from 792 points down, and the keys
    /// lie below the screen.
    fn hardware_keyboard_with_accessory() -> Element {
        let strip = at(
            element(0, "_UIRemoteKeyboardPlaceholderView"),
            [0.0, 792.0, 402.0, 82.0],
        );
        let backdrop = at(
            element(0, "UIKBInputBackdropView"),
            [0.0, 874.0, 402.0, 250.0],
        );
        let key = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.label = Some("1".into())
            }),
            [6.0, 897.0, 126.0, 52.0],
        );
        let keys = at(
            with(element(19, "UIKeyboardAutomatic"), |e| {
                e.children = vec![key]
            }),
            [0.0, 891.0, 402.0, 233.0],
        );
        let host = at(
            with(element(0, "UIInputSetHostView"), |e| {
                e.children = vec![strip, backdrop, keys]
            }),
            [0.0, 792.0, 402.0, 332.0],
        );
        with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
            e.children = vec![with(element(0, "UIInputSetContainerView"), |e| {
                e.children = vec![host]
            })]
        })
    }

    /// Bluesky's search screen with its typeahead up, as the two reads of
    /// task 10.22's spike saw it on iOS 26.5, containers trimmed and names
    /// replaced: the screen's safe area view holds the screen's own empty
    /// view, the header with the search field, the Explore page's scroll
    /// view and the typeahead, which Bluesky marks `accessibilityViewIsModal`
    /// (React Native flattens the views between them, so the header is one
    /// of its siblings); the tab bar lies in another branch. A read that
    /// honours modal views (`honoured`) keeps only the typeahead of the safe
    /// area view's four children, and says it has four.
    fn bluesky_search(honoured: bool) -> Element {
        const SCREEN: [f64; 4] = [0.0, 0.0, 402.0, 874.0];
        let view = |frame: [f64; 4], children: Vec<Element>| {
            at(
                with(element(0, "RCTViewComponentView"), |e| {
                    e.children = children
                }),
                frame,
            )
        };
        let screen = with(view(SCREEN, vec![]), |e| {
            e.identifier = Some("searchScreen".into())
        });
        let field = at(
            with(element(types::TEXT_FIELD, "RCTUITextField"), |e| {
                e.identifier = Some("searchScreenInput".into());
                e.placeholder = Some("Search".into());
                e.value = Some("nobel".into());
            }),
            [93.0, 114.0, 281.0, 44.33],
        );
        let cancel = button(
            "RCTViewComponentView",
            None,
            "Cancel search",
            [16.0, 119.67, 33.0, 33.0],
        );
        let header = view([0.0, 62.0, 402.0, 104.33], vec![cancel, field]);
        let feed = at(
            with(element(42, "RCTViewComponentView"), |e| {
                e.label = Some("Placeholder feed".into())
            }),
            [0.0, 367.33, 402.0, 111.0],
        );
        let explore = at(
            with(element(0, "RCTScrollViewComponentView"), |e| {
                e.children = vec![feed]
            }),
            [0.0, 166.33, 402.0, 707.67],
        );
        let search_for = at(
            with(element(0, "RCTViewComponentView"), |e| {
                e.label = Some("Search for “nobel”".into())
            }),
            [0.0, 166.33, 402.0, 52.67],
        );
        let account = at(
            with(element(42, "RCTViewComponentView"), |e| {
                e.identifier = Some("searchAutoCompleteResult-placeholder".into());
                e.label = Some("Placeholder Account".into());
            }),
            [0.0, 219.0, 402.0, 60.0],
        );
        let typeahead = view([0.0, 166.33, 402.0, 707.67], vec![search_for, account]);
        let kept = if honoured {
            vec![typeahead]
        } else {
            vec![screen, header, explore, typeahead]
        };
        let safe_area = at(
            with(element(0, "RNSSafeAreaViewComponentView"), |e| {
                e.children = kept
            }),
            SCREEN,
        );
        let home = button(
            "RCTViewComponentView",
            Some("bottomBarHomeBtn"),
            "Home",
            [8.0, 793.0, 77.33, 47.0],
        );
        let tab_bar = view([0.0, 791.0, 402.0, 83.0], vec![home]);
        let mut root = counted(with(element(1, "UIApplication"), |e| {
            e.label = Some("Bluesky".into());
            e.children = vec![with(element(2, "UIWindow"), |e| {
                e.children = vec![safe_area, tab_bar]
            })];
        }));
        root.children[0].children[0].children_count = Some(4);
        root
    }

    fn size(element: &Element) -> u32 {
        1 + element.children.iter().map(size).sum::<u32>()
    }

    /// SpringBoard under the location permission alert, containers trimmed:
    /// a window of the status bar's and the one holding the alert.
    fn springboard_alert() -> Read {
        let alert = alert_container(
            "Allow “FixtureSwiftUI” to use your location?",
            "Don’t Allow",
            None,
        );
        let status_bar = with(element(2, "UIWindow"), |e| {
            e.children = vec![at(
                element(0, "_SBSystemApertureMagiciansCurtainView"),
                [138.33, 14.0, 125.33, 36.67],
            )]
        });
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![presentation(alert)]
        });
        let mut read = read(with(element(1, "SpringBoard"), |e| {
            e.label = Some(" ".into());
            e.children = vec![status_bar, window];
        }));
        read.owner = Owner {
            pid: 22789,
            bundle_id: Some(SPRINGBOARD.into()),
            name: "SpringBoard".into(),
            system: true,
        };
        read
    }

    /// What the runtime reports as each node's child count: everything the
    /// read delivered.
    fn counted(mut element: Element) -> Element {
        element.children = element.children.into_iter().map(counted).collect();
        element.children_count = Some(element.children.len() as u64);
        element
    }

    /// UIKit's dimming view behind a presented sheet: three screens wide and
    /// tall around the screen, taking touches or not.
    fn dimming(takes_touches: Option<bool>) -> Element {
        at(
            with(element(0, DIMMING_CLASS), |e| {
                e.user_interaction = takes_touches
            }),
            [-402.0, -874.0, 1206.0, 2622.0],
        )
    }

    /// A sheet UIKit presents: a transition view holding `dimming` and the
    /// sheet's drop shadow view at `frame` with `content`.
    fn sheet(dimming: Element, frame: [f64; 4], content: Vec<Element>) -> Element {
        let shadow = at(
            with(element(0, "UIDropShadowView"), |e| e.children = content),
            frame,
        );
        with(element(0, PRESENTATION_CLASS), |e| {
            e.children = vec![dimming, shadow]
        })
    }

    /// The controller a sheet is presented from, in its transition view:
    /// its drop shadow view holds a dimming view of its own, which takes
    /// touches, under the content.
    fn presenting(content: Vec<Element>) -> Element {
        let mut children = vec![dimming(Some(true))];
        children.extend(content);
        with(element(0, PRESENTATION_CLASS), |e| {
            e.children = vec![with(element(0, "UIDropShadowView"), |e| {
                e.children = children
            })]
        })
    }

    /// The text effects window UIKit keeps next to an application's own,
    /// whose gesture view spans the screen.
    fn text_effects() -> Element {
        with(element(2, "UITextEffectsWindow"), |e| {
            e.children = vec![with(element(0, "UITrackingWindowView"), |e| {
                e.children = vec![element(0, "UIEditingOverlayGestureView")]
            })]
        })
    }

    /// The text effects window with iOS's edit menu up over the SwiftUI
    /// fixture's username field and the keyboard up, as the reader read it on
    /// iOS 26.5 for task 7.1 of rn-app-fixes, glass views trimmed: the
    /// gesture view and the menu's container span the screen, the keyboard's
    /// placeholder holds the keyboard's place from 539 points down, and the
    /// menu's list, 121 to 165 points down, holds its four cells and the
    /// arrows that page it.
    fn edit_menu() -> Element {
        let placeholder = at(
            with(element(0, "UIKeyboardItemContainerView"), |e| {
                e.children = vec![at(
                    with(element(0, "_UIRemoteKeyboardPlaceholderView"), |e| {
                        e.identifier = Some("inputView".into())
                    }),
                    [0.0, 539.0, 402.0, 335.0],
                )]
            }),
            [0.0, 539.0, 402.0, 335.0],
        );
        let cell = |label: &str, frame: [f64; 4]| {
            at(
                with(element(75, "UICollectionViewCell"), |e| {
                    e.label = Some(label.into())
                }),
                frame,
            )
        };
        let cells = at(
            with(element(32, "UICollectionView"), |e| {
                e.children = vec![
                    cell("Paste", [20.0, 121.0, 70.33, 44.0]),
                    cell("Select", [90.33, 121.0, 75.33, 44.0]),
                    cell("Select All", [165.67, 121.0, 96.33, 44.0]),
                    cell("AutoFill", [262.0, 121.0, 83.0, 44.0]),
                ]
            }),
            [16.0, 121.0, 333.0, 44.0],
        );
        let list = at(
            with(element(0, "_UIEditMenuListView"), |e| {
                e.children = vec![
                    cells,
                    button("UIButton", None, "Back", [-15.0, 125.0, 36.0, 36.0]),
                    button("UIButton", None, "Forward", [345.0, 125.0, 36.0, 36.0]),
                ]
            }),
            [16.0, 121.0, 325.0, 44.0],
        );
        with(element(2, "UITextEffectsWindow"), |e| {
            e.children = vec![
                with(element(0, "UITrackingWindowView"), |e| {
                    e.children = vec![element(0, "UIEditingOverlayGestureView"), placeholder]
                }),
                with(element(0, "_UIEditMenuContainerView"), |e| {
                    e.children = vec![list]
                }),
            ]
        })
    }

    /// Contacts' New Contact sheet over its list, as the reader read it on
    /// iOS 26.5, containers trimmed: the list in the presenting transition
    /// view, the sheet with its grabber and navigation bar in another, the
    /// text effects window, and the keyboard for the focused first field.
    /// Every node reports the children it delivered.
    fn contacts_sheet(takes_touches: Option<bool>) -> Element {
        let contact = at(
            with(element(75, "UICollectionViewListCell"), |e| {
                e.label = Some("John Appleseed".into())
            }),
            [2.0, 154.0, 384.0, 60.0],
        );
        let grabber = button(
            "_UIGrabber",
            None,
            "Sheet Grabber",
            [163.0, 57.0, 76.0, 25.0],
        );
        let title = at(
            with(element(48, "UILabel"), |e| {
                e.label = Some("New Contact".into());
                e.traits = traits::HEADER;
            }),
            [149.0, 90.0, 103.0, 21.0],
        );
        let bar = at(
            with(element(21, "UINavigationBar"), |e| {
                e.identifier = Some("New Contact".into());
                e.children = vec![title];
            }),
            [0.0, 78.0, 402.0, 54.0],
        );
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![
                presenting(vec![contact]),
                sheet(
                    dimming(takes_touches),
                    [0.0, 62.0, 402.0, 812.0],
                    vec![grabber, bar],
                ),
            ]
        });
        counted(with(element(1, "UIApplication"), |e| {
            e.label = Some("Contacts".into());
            e.children = vec![window, text_effects(), keyboard()];
        }))
    }

    /// Bluesky's hosting-provider sheet over its sign-in form, from the raw
    /// tree of the Bluesky smoke test (reports/10.4-rn-smoke.md): a sheet at
    /// the bottom of the screen, whose dimming view, like the presenting
    /// controller's, reads "dismiss popup" and PopoverDismissRegion.
    fn bluesky_sheet() -> Element {
        let dismiss = |e: &mut Element| {
            e.label = Some("dismiss popup".into());
            e.identifier = Some("PopoverDismissRegion".into());
        };
        let username = at(
            with(element(49, "RCTUITextField"), |e| {
                e.identifier = Some("loginUsernameInput".into());
                e.label = Some("Username or email address".into());
            }),
            [56.0, 195.67, 314.0, 44.33],
        );
        let form = with(presenting(vec![username]), |e| {
            let shadow = &mut e.children[0];
            dismiss(&mut shadow.children[0]);
        });
        let automatic = at(
            with(element(0, "RCTViewComponentView"), |e| {
                e.identifier = Some("automaticSelectBtn".into());
                e.label = Some("Automatic".into());
            }),
            [34.89, 609.95, 166.11, 38.41],
        );
        let done = button(
            "RCTViewComponentView",
            Some("doneBtn"),
            "Done",
            [31.04, 800.39, 339.91, 42.57],
        );
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![
                form,
                sheet(
                    with(dimming(Some(true)), dismiss),
                    [8.0, 545.29, 386.0, 320.71],
                    vec![automatic, done],
                ),
            ]
        });
        counted(with(element(1, "UIApplication"), |e| {
            e.label = Some("Blue Sky".into());
            e.children = vec![window, text_effects()];
        }))
    }

    fn window_ids(snapshot: &Snapshot) -> Vec<u32> {
        snapshot.windows.iter().map(|window| window.id).collect()
    }

    #[test]
    fn a_read_with_the_keyboard_up_is_not_truncated() {
        let mut root = login();
        root.children.push(keyboard());
        let snapshot = snapshot(&read(counted(root)));
        assert!(
            snapshot.truncated.is_empty(),
            "the keyboard's window moved out; nothing was cut: {:?}",
            snapshot.truncated
        );
        assert_eq!(window_ids(&snapshot), [4242 | KEYBOARD_WINDOW, 4242]);
        assert!(holds(&snapshot.windows[0], "label:q"));
    }

    #[test]
    fn an_alert_moved_to_its_own_window_leaves_the_read_whole() {
        for root in [swiftui_alert(), expo_alert()] {
            let snapshot = snapshot(&read(counted(root)));
            assert!(snapshot.truncated.is_empty(), "{:?}", snapshot.truncated);
            assert!(snapshot.windows.iter().any(|window| window.modal));
        }
    }

    #[test]
    fn a_sheet_that_takes_touches_moves_to_a_modal_window_above_the_screen() {
        let snapshot = snapshot(&read(contacts_sheet(Some(true))));
        assert!(snapshot.truncated.is_empty(), "{:?}", snapshot.truncated);
        assert_eq!(
            window_ids(&snapshot),
            [4242 | KEYBOARD_WINDOW, 4242 | SHEET_WINDOW, 4242]
        );
        let [keyboard, sheet, application] = &snapshot.windows[..] else {
            unreachable!()
        };
        assert!(sheet.modal);
        assert_eq!(sheet.kind, WindowType::APPLICATION);
        assert_eq!(sheet.title.as_deref(), Some("New Contact"));
        assert!(
            sheet
                .flags
                .contains(WindowFlags::ACTIVE | WindowFlags::FOCUSED)
        );
        assert!(holds(sheet, "label:Sheet Grabber"));
        assert!(!holds(sheet, "label:John Appleseed"));
        assert_eq!(
            class(&snapshot, sheet.root.as_ref().unwrap()),
            PRESENTATION_CLASS
        );
        assert!(!application.modal);
        assert!(application.flags.is_empty(), "the sheet has the focus");
        assert!(
            holds(application, "label:John Appleseed"),
            "the application keeps what the sheet covers"
        );
        assert!(!holds(application, "label:Sheet Grabber"));
        assert!(keyboard.layer > sheet.layer && sheet.layer > application.layer);
        assert_eq!(sheet.package, application.package);
        assert_eq!(sheet.emits_events, Some(false));
    }

    #[test]
    fn blueskys_bottom_sheet_is_a_modal_window_and_its_presenter_is_not() {
        let snapshot = snapshot(&read(bluesky_sheet()));
        assert!(snapshot.truncated.is_empty(), "{:?}", snapshot.truncated);
        assert_eq!(window_ids(&snapshot), [4242 | SHEET_WINDOW, 4242]);
        let [sheet, application] = &snapshot.windows[..] else {
            unreachable!()
        };
        assert!(sheet.modal);
        assert!(holds(sheet, "automaticSelectBtn") && holds(sheet, "doneBtn"));
        assert_eq!(
            sheet.bounds,
            Bounds::new(0, 0, 1206, 2622),
            "the window spans the transition view, the screen"
        );
        assert!(!application.modal);
        assert!(holds(application, "loginUsernameInput"));
    }

    #[test]
    fn a_sheet_that_lets_touches_through_stays_in_the_application_window() {
        for takes_touches in [Some(false), None] {
            let snapshot = snapshot(&read(contacts_sheet(takes_touches)));
            assert_eq!(
                window_ids(&snapshot),
                [4242 | KEYBOARD_WINDOW, 4242],
                "{takes_touches:?}"
            );
            let application = &snapshot.windows[1];
            assert!(!application.modal);
            assert!(application.flags.contains(WindowFlags::ACTIVE));
            assert!(holds(application, "label:Sheet Grabber"));
        }
    }

    #[test]
    fn a_dimming_view_that_does_not_span_the_screen_dims_nothing() {
        let mut root = contacts_sheet(Some(true));
        root.children[0].children[1].children[0].frame = Some([0.0, 700.0, 402.0, 174.0]);
        let snapshot = snapshot(&read(root));
        assert_eq!(window_ids(&snapshot), [4242 | KEYBOARD_WINDOW, 4242]);
    }

    #[test]
    fn an_alert_over_a_sheet_is_the_top_most_modal() {
        let mut root = contacts_sheet(Some(true));
        let alert = presentation(alert_container("Discard changes?", "Discard", None));
        root.children[0].children.push(counted(alert));
        root.children[0].children_count = Some(3);
        let snapshot = snapshot(&read(root));
        assert!(snapshot.truncated.is_empty(), "{:?}", snapshot.truncated);
        assert_eq!(
            window_ids(&snapshot),
            [
                4242 | KEYBOARD_WINDOW,
                4242 | ALERT_WINDOW,
                4242 | SHEET_WINDOW,
                4242
            ]
        );
        let layers: Vec<i32> = snapshot.windows.iter().map(|window| window.layer).collect();
        assert!(
            layers.windows(2).all(|pair| pair[0] > pair[1]),
            "{layers:?}"
        );
        let [_, alert, sheet, application] = &snapshot.windows[..] else {
            unreachable!()
        };
        assert!(alert.modal && sheet.modal && !application.modal);
        assert!(alert.flags.contains(WindowFlags::FOCUSED));
        assert!(sheet.flags.is_empty() && application.flags.is_empty());
    }

    #[test]
    fn system_ui_keeps_a_sheet_in_its_window() {
        let mut springboard = springboard_alert();
        springboard.root.children = vec![with(element(2, "UIWindow"), |e| {
            e.children = vec![
                presenting(vec![]),
                sheet(dimming(Some(true)), [0.0, 62.0, 402.0, 812.0], vec![]),
            ]
        })];
        let snapshot = snapshot(&springboard);
        assert_eq!(window_ids(&snapshot), [22789]);
        assert!(!snapshot.windows[0].modal);
    }

    #[test]
    fn one_window_per_process_named_by_its_pid_bundle_and_label() {
        let snapshot = snapshot(&read(login()));
        assert_eq!(snapshot.windows.len(), 1);
        let window = &snapshot.windows[0];
        assert_eq!(window.id, 4242);
        assert_eq!(window.kind, WindowType::APPLICATION);
        assert_eq!(
            window
                .package
                .map(|i| snapshot.strings[i as usize].as_str()),
            Some("dev.mobipilot.fixture.swiftui")
        );
        assert_eq!(window.title.as_deref(), Some("FixtureSwiftUI"));
        assert_eq!(window.bounds, Bounds::new(0, 0, 1206, 2622));
        assert!(window.flags.contains(WindowFlags::ACTIVE));
        let root = window.root.as_ref().expect("a root");
        assert_eq!(class(&snapshot, root), "XCUIElementTypeApplication");
        assert_eq!(root.desc.as_deref(), Some("FixtureSwiftUI"));
        assert_eq!(snapshot.node_count, 9);
        assert!(snapshot.truncated.is_empty());
    }

    #[test]
    fn classes_are_type_names_or_the_platform_class_of_untyped_elements() {
        let snapshot = snapshot(&read(login()));
        let classes: Vec<&str> = nodes(&snapshot)
            .into_iter()
            .map(|node| class(&snapshot, node))
            .collect();
        assert_eq!(
            classes,
            [
                "XCUIElementTypeApplication",
                "XCUIElementTypeWindow",
                "SwiftUI.AccessibilityNode",
                "XCUIElementTypeTextField",
                "XCUIElementTypeSecureTextField",
                "XCUIElementTypeButton",
                "XCUIElementTypeStaticText",
                "XCUIElementTypeTabBar",
                "XCUIElementTypeButton",
            ]
        );
        let alert = with(element(3, "_UIAlertControllerPhoneTVMacView"), |e| {
            e.label = Some("In-app alert".into())
        });
        assert_eq!(class_name(4, &alert), "_UIAlertControllerPhoneTVMacView");
        let header = with(element(48, "UILabel"), |e| e.traits = traits::HEADER);
        assert_eq!(class_name(3, &header), "XCUIElementTypeHeading");
        let untyped = Element::default();
        assert_eq!(class_name(3, &untyped), "XCUIElementTypeOther");
        assert_eq!(
            class_name(
                3,
                &with(Element::default(), |e| e.automation_type = Some(3))
            ),
            "XCUIElementTypeGroup"
        );
    }

    #[test]
    fn labels_values_and_placeholders_become_descriptions_and_text() {
        let snapshot = snapshot(&read(login()));
        let username = by_id(&snapshot, "login-username");
        assert_eq!(username.desc.as_deref(), Some("Username"));
        assert_eq!(
            username.text, None,
            "an empty field's value is its placeholder"
        );
        let submit = by_id(&snapshot, "login-submit");
        assert_eq!(submit.desc.as_deref(), Some("Sign in"));
        assert_eq!(submit.text, None);

        let typed = snapshot_of(with(element(49, "UITextField"), |e| {
            e.identifier = Some("field".into());
            e.label = Some("Username".into());
            e.value = Some("alice".into());
            e.placeholder = Some("Username".into());
        }));
        let field = by_id(&typed, "field");
        assert_eq!(field.desc.as_deref(), Some("Username"));
        assert_eq!(field.text.as_deref(), Some("alice"));
    }

    fn snapshot_of(child: Element) -> Snapshot {
        let root = with(element(1, "UIApplication"), |e| e.children = vec![child]);
        snapshot(&read(root))
    }

    #[test]
    fn flags_come_from_the_type_and_traits() {
        let snapshot = snapshot(&read(login()));
        let username = by_id(&snapshot, "login-username");
        for flag in [NodeFlags::EDITABLE, NodeFlags::ENABLED, NodeFlags::VISIBLE] {
            assert!(username.flags.contains(flag), "{flag:?}");
        }
        assert!(!username.flags.contains(NodeFlags::PASSWORD));
        assert!(!username.flags.contains(NodeFlags::FOCUSED));
        let password = by_id(&snapshot, "login-password");
        assert!(password.flags.contains(NodeFlags::PASSWORD));
        let submit = by_id(&snapshot, "login-submit");
        assert!(submit.flags.contains(NodeFlags::CLICKABLE));
        assert!(!submit.flags.contains(NodeFlags::SELECTED));
        let tab = by_id(&snapshot, "tab-login");
        assert!(tab.flags.contains(NodeFlags::SELECTED));

        let focused = snapshot_of(with(element(49, "UITextField"), |e| {
            e.identifier = Some("field".into());
            e.traits = 0x22_0024_0000;
        }));
        assert!(by_id(&focused, "field").flags.contains(NodeFlags::FOCUSED));

        let disabled = snapshot_of(with(element(9, "UIButton"), |e| {
            e.identifier = Some("off".into());
            e.traits = traits::BUTTON | traits::NOT_ENABLED;
        }));
        assert!(!by_id(&disabled, "off").flags.contains(NodeFlags::ENABLED));

        let switch = snapshot_of(with(element(40, "UISwitch"), |e| {
            e.identifier = Some("toggle".into());
            e.label = Some("Animate".into());
            e.value = Some("1".into());
        }));
        let toggle = by_id(&switch, "toggle");
        assert!(toggle.flags.contains(NodeFlags::CHECKABLE));
        assert!(toggle.flags.contains(NodeFlags::CHECKED));
        assert_eq!(toggle.text, None, "a switch's value is its checked flag");
    }

    #[test]
    fn only_frames_on_screen_are_visible() {
        let below = at(
            with(element(75, "UICollectionViewCell"), |e| {
                e.identifier = Some("cell-500".into())
            }),
            [8.0, 2400.0, 19.33, 27.67],
        );
        let empty = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.identifier = Some("padding".into())
            }),
            [0.0, 583.0, 0.0, 0.0],
        );
        let root = with(element(1, "UIApplication"), |e| {
            e.children = vec![below, empty]
        });
        let snapshot = snapshot(&read(root));
        assert!(
            !by_id(&snapshot, "cell-500")
                .flags
                .contains(NodeFlags::VISIBLE)
        );
        assert!(
            !by_id(&snapshot, "padding")
                .flags
                .contains(NodeFlags::VISIBLE)
        );
    }

    #[test]
    fn bounds_are_pixels_rounded_from_points() {
        let snapshot = snapshot(&read(login()));
        let submit = by_id(&snapshot, "login-submit");
        assert_eq!(submit.bounds, Bounds::new(48, 534, 274, 637));
    }

    #[test]
    fn node_ids_are_unique_in_pre_order_and_strings_are_shared() {
        let snapshot = snapshot(&read(login()));
        let ids: Vec<u32> = nodes(&snapshot).iter().map(|node| node.id).collect();
        assert_eq!(ids, (1..=9).collect::<Vec<u32>>());
        let buttons = snapshot
            .strings
            .iter()
            .filter(|s| *s == "XCUIElementTypeButton")
            .count();
        assert_eq!(buttons, 1);
    }

    #[test]
    fn the_keyboard_window_becomes_an_input_method_window_on_top() {
        let key = at(
            with(element(20, "UIAccessibilityElementKBKey"), |e| {
                e.label = Some("q".into())
            }),
            [4.67, 590.0, 39.33, 54.0],
        );
        let keyboard = with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
            e.children = vec![key]
        });
        let mut root = login();
        root.children.push(keyboard);
        let snapshot = snapshot(&read(root));
        assert_eq!(snapshot.windows.len(), 2);
        let top = &snapshot.windows[0];
        assert_eq!(top.kind, WindowType::INPUT_METHOD);
        assert_eq!(top.id, 4242 | KEYBOARD_WINDOW);
        assert_eq!(top.layer, 1);
        let keys = top
            .root
            .as_ref()
            .expect("the keyboard window")
            .children
            .len();
        assert_eq!(keys, 1);
        let app = &snapshot.windows[1];
        assert_eq!(app.id, 4242);
        assert_eq!(snapshot.node_count, 11);
        let app_nodes = {
            let one = Snapshot {
                windows: vec![app.clone()],
                ..snapshot.clone()
            };
            nodes(&one).len()
        };
        assert_eq!(app_nodes, 9, "the keys left the application's window");
    }

    /// Task 10.21: the window spans the screen, so with its frame as its
    /// bounds the mirror counted every element under it, the sign-in button
    /// and the search history above the keyboard included, as 0% in view.
    #[test]
    fn the_keyboard_window_covers_the_input_views_it_holds_not_the_screen() {
        let mut root = login();
        root.children.push(bluesky_keyboard());
        let snapshot = snapshot(&read(counted(root)));
        let keyboard = &snapshot.windows[0];
        assert_eq!(keyboard.kind, WindowType::INPUT_METHOD);
        assert_eq!(
            keyboard.bounds,
            Bounds::new(0, 1617, 1206, 2622),
            "the host view's frame: the prediction bar from 539 points down, the keys and the dock"
        );
        assert_eq!(
            keyboard.root.as_ref().expect("the window's node").bounds,
            Bounds::new(0, 0, 1206, 2622),
            "the window's own node keeps the window's frame"
        );
        assert!(holds(keyboard, "label:q") && holds(keyboard, "dictation"));
    }

    #[test]
    fn a_keyboard_sliding_in_covers_only_its_part_on_screen() {
        let mut root = login();
        let mut sliding = bluesky_keyboard();
        sliding.children[0].children[0].frame = Some([0.0, 800.0, 402.0, 335.0]);
        root.children.push(sliding);
        let snapshot = snapshot(&read(counted(root)));
        assert_eq!(snapshot.windows[0].bounds, Bounds::new(0, 2400, 1206, 2622));
    }

    /// Task 6.1 of rn-app-fixes: with a hardware keyboard connected iOS
    /// keeps the keyboard's window while a field has the focus, its keys
    /// below the screen, and the wrapper around the prediction bar's scroll
    /// view reached onto the screen from 274 points down, so the window
    /// counted as a keyboard over everything below that: the fifth
    /// production-app run's sign-in screen read wholly under it, and a tap on a
    /// tab of the SwiftUI fixture was refused under a keyboard the screen
    /// did not show. A view wholly off the screen draws nothing there, nor
    /// does what it holds.
    #[test]
    fn a_keyboard_window_whose_keys_lie_below_the_screen_covers_nothing() {
        let mut root = login();
        root.children.push(hardware_keyboard());
        let snapshot = snapshot(&read(counted(root)));
        let keyboard = &snapshot.windows[0];
        assert_eq!(keyboard.kind, WindowType::INPUT_METHOD);
        assert_eq!(
            keyboard.bounds,
            Bounds::default(),
            "the window draws nothing on the screen"
        );
        assert!(
            holds(keyboard, "label:q"),
            "the keys stay in the window, below the screen"
        );
    }

    /// Task 6.1 of rn-app-fixes: under a hardware keyboard the window keeps
    /// the strip of a field's keyboard toolbar at the bottom of the screen,
    /// which is all it covers.
    #[test]
    fn a_keyboard_window_under_a_hardware_keyboard_covers_the_strip_it_keeps_for_a_toolbar() {
        let mut root = login();
        root.children.push(hardware_keyboard_with_accessory());
        let snapshot = snapshot(&read(counted(root)));
        assert_eq!(
            snapshot.windows[0].bounds,
            Bounds::new(0, 2376, 1206, 2622),
            "the strip from 792 points down"
        );
    }

    #[test]
    fn a_keyboard_window_that_shows_nothing_covers_nothing() {
        let mut root = login();
        root.children
            .push(with(element(2, KEYBOARD_WINDOW_CLASS), |e| {
                e.children = vec![element(0, "UIInputSetContainerView")]
            }));
        let snapshot = snapshot(&read(counted(root)));
        let keyboard = &snapshot.windows[0];
        assert_eq!(keyboard.kind, WindowType::INPUT_METHOD);
        assert_eq!(keyboard.bounds, Bounds::default());
    }

    /// The application's windows, the children of its element, in the
    /// application's window of `snapshot`.
    fn app_windows(snapshot: &Snapshot) -> &[Node] {
        let app = snapshot.windows.last().expect("the application's window");
        &app.root
            .as_ref()
            .expect("the application's element")
            .children
    }

    /// Task 7.1 of rn-app-fixes: iOS's edit menu lives in the text effects
    /// window, which spans the screen and lets touches through outside what
    /// it draws; with the window's frame as its bounds the mirror took it
    /// for a view drawn over the whole application, and with the menu up the
    /// sixth production-app run's interactive listing held the menu's cells
    /// alone, every element of the application out of view. The window
    /// covers the menu's strip, what it draws, the keyboard's placeholder in
    /// it drawing nothing.
    #[test]
    fn the_edit_menus_window_covers_the_strip_its_cells_draw_on() {
        let mut root = login();
        root.children.push(edit_menu());
        let snapshot = snapshot(&read(counted(root)));
        let [screen, menu] = app_windows(&snapshot) else {
            panic!("the application's window and the text effects window");
        };
        assert_eq!(
            screen.bounds,
            Bounds::new(0, 0, 1206, 2622),
            "the application's own window keeps its frame"
        );
        assert_eq!(class(&snapshot, menu), "XCUIElementTypeWindow");
        assert_eq!(
            menu.bounds,
            Bounds::new(48, 363, 1023, 495),
            "the menu's list, 16 to 341 points across and 121 to 165 down"
        );
        assert!(menu.flags.contains(NodeFlags::VISIBLE));
        assert!(
            snapshot
                .windows
                .iter()
                .any(|window| holds(window, "label:Paste"))
        );
    }

    /// Task 7.1 of rn-app-fixes: the text effects window that draws nothing
    /// a user reads, its gesture view spanning the screen and the keyboard's
    /// placeholder holding the keyboard's place, covers nothing; the
    /// keyboard's window keeps what it draws.
    #[test]
    fn a_system_window_that_draws_nothing_covers_nothing() {
        let mut quiet = edit_menu();
        quiet.children.truncate(1);
        for window in [text_effects(), quiet] {
            let mut root = login();
            root.children.push(window);
            root.children.push(bluesky_keyboard());
            let snapshot = snapshot(&read(counted(root)));
            let [_, effects] = app_windows(&snapshot) else {
                panic!("the application's window and the text effects window");
            };
            assert_eq!(effects.bounds, Bounds::default());
            assert!(!effects.flags.contains(NodeFlags::VISIBLE));
            assert_eq!(
                snapshot.windows[0].bounds,
                Bounds::new(0, 1617, 1206, 2622),
                "the keyboard's window keeps its host view's frame"
            );
        }
    }

    /// Task 10.22: no attribute says a view is modal, but a read that
    /// honours modal views leaves its siblings out and still counts them.
    #[test]
    fn a_read_honouring_modal_views_that_left_children_out_was_pruned() {
        let limits = Limits::default();
        assert!(pruned(&bluesky_search(true), &limits));
        assert!(
            !pruned(&bluesky_search(false), &limits),
            "every element delivers the children it counts"
        );
        let budget = Limits {
            max_nodes: size(&bluesky_search(true)) - 1,
            ..limits
        };
        assert!(
            !pruned(&bluesky_search(true), &budget),
            "a read the node budget cut says nothing about modal views"
        );
        let mut leaf = bluesky_search(false);
        leaf.children[0].children[1].children[0].children_count = Some(3);
        assert!(
            !pruned(&leaf, &limits),
            "an element at the depth limit comes without its children"
        );
    }

    #[test]
    fn the_view_a_pruned_read_kept_is_marked_modal_in_the_whole_read() {
        let mut whole = bluesky_search(false);
        mark_modal(&mut whole, &bluesky_search(true));
        let snapshot = snapshot(&read(whole));
        let marked: Vec<&Node> = nodes(&snapshot)
            .into_iter()
            .filter(|node| node.flags.contains(NodeFlags::MODAL))
            .collect();
        assert_eq!(marked.len(), 1, "{marked:?}");
        assert_eq!(marked[0].bounds, Bounds::new(0, 499, 1206, 2622));
        assert_eq!(marked[0].children.len(), 2, "the typeahead's two rows");
        assert!(
            holds(&snapshot.windows[0], "label:Placeholder feed"),
            "the whole read keeps what the typeahead covers, for the mirror"
        );
    }

    /// The typeahead fades in, so the second read can find it elsewhere; the
    /// header, as nameless and of the same class, is not taken for it.
    #[test]
    fn a_kept_view_that_moved_between_the_reads_is_found_by_what_it_holds() {
        let mut whole = bluesky_search(false);
        whole.children[0].children[0].children[3].frame = Some([0.0, 186.33, 402.0, 707.67]);
        mark_modal(&mut whole, &bluesky_search(true));
        let marked: Vec<bool> = whole.children[0].children[0]
            .children
            .iter()
            .map(|child| child.modal)
            .collect();
        assert_eq!(marked, [false, false, false, true]);
    }

    #[test]
    fn nothing_is_marked_when_the_reads_disagree() {
        let mut whole = bluesky_search(false);
        whole.children[0].children[0].children.pop();
        whole.children[0].children[0].children_count = Some(3);
        mark_modal(&mut whole, &bluesky_search(true));
        let snapshot = snapshot(&read(whole));
        assert!(
            nodes(&snapshot)
                .iter()
                .all(|node| !node.flags.contains(NodeFlags::MODAL))
        );
    }

    #[test]
    fn system_ui_owns_a_system_window_titled_by_its_name() {
        let mut springboard = read(with(element(1, "SpringBoard"), |e| {
            e.label = Some(" ".into())
        }));
        springboard.owner = Owner {
            pid: 22789,
            bundle_id: Some(SPRINGBOARD.into()),
            name: "SpringBoard".into(),
            system: true,
        };
        let snapshot = snapshot(&springboard);
        let window = &snapshot.windows[0];
        assert_eq!(window.kind, WindowType::SYSTEM);
        assert_eq!(window.title.as_deref(), Some("SpringBoard"));
        assert_eq!(window.root.as_ref().unwrap().desc, None);
    }

    #[test]
    fn an_in_app_alert_moves_to_a_modal_window_above_the_application() {
        let snapshot = snapshot(&read(swiftui_alert()));
        assert_eq!(snapshot.windows.len(), 2, "{:?}", snapshot.windows);
        let (alert, app) = (&snapshot.windows[0], &snapshot.windows[1]);
        assert!(alert.modal, "the alert's window is a modal");
        assert_eq!(alert.id, 4242 | ALERT_WINDOW);
        assert_eq!(alert.kind, WindowType::APPLICATION);
        assert_eq!(alert.layer, 1);
        assert_eq!(alert.package, app.package);
        assert_eq!(alert.title.as_deref(), Some("In-app alert"));
        assert_eq!(alert.flags, WindowFlags::ACTIVE | WindowFlags::FOCUSED);
        assert_eq!(alert.bounds, Bounds::new(0, 0, 1206, 2622));
        assert_eq!(alert.owner, None);
        let presentation = alert.root.as_ref().expect("the alert's presentation");
        assert_eq!(class(&snapshot, presentation), "UITransitionView");
        assert!(holds(alert, "inapp-alert-ok"));
        assert!(!holds(alert, "system-permission"));

        assert!(!app.modal, "the application's window is not a modal");
        assert_eq!(app.id, 4242);
        assert_eq!(app.layer, 0);
        assert_eq!(
            app.flags,
            WindowFlags::EMPTY,
            "the alert's window has the focus"
        );
        assert!(
            holds(app, "system-permission"),
            "what the alert covers stays in the payload, for the mirror"
        );
        assert!(!holds(app, "inapp-alert-ok"));
        assert_eq!(snapshot.node_count, 9);
        assert_eq!(nodes(&snapshot).len(), 9, "no node is lost");
    }

    #[test]
    fn an_alert_in_a_window_of_its_own_moves_with_its_presentation() {
        let snapshot = snapshot(&read(expo_alert()));
        assert_eq!(snapshot.windows.len(), 2, "{:?}", snapshot.windows);
        let (alert, app) = (&snapshot.windows[0], &snapshot.windows[1]);
        assert!(alert.modal && !app.modal);
        assert_eq!(alert.id, 4242 | ALERT_WINDOW);
        assert_eq!(alert.title.as_deref(), Some("In-app alert"));
        let presentation = alert.root.as_ref().expect("the alert's presentation");
        assert_eq!(class(&snapshot, presentation), "UITransitionView");
        assert_eq!(
            presentation.children.len(),
            3,
            "the dimming views and the alert"
        );
        assert!(holds(alert, "label:OK"));
        assert!(holds(app, "system-permission"));
        // The alert's window stays in the application's, holding only the
        // empty view of the controller that presented the alert.
        let application = app.root.as_ref().expect("the application");
        assert_eq!(application.children.len(), 2);
        assert!(!holds(app, "label:OK"));
    }

    #[test]
    fn an_alert_that_is_not_on_screen_stays_where_it_is() {
        let mut root = swiftui_alert();
        root.children[0].children[1].children[2].frame = Some([41.0, 375.0, 0.0, 0.0]);
        let snapshot = snapshot(&read(root));
        assert_eq!(snapshot.windows.len(), 1);
        assert!(!snapshot.windows[0].modal);
        assert_eq!(
            snapshot.windows[0].flags,
            WindowFlags::ACTIVE | WindowFlags::FOCUSED
        );
    }

    #[test]
    fn system_ui_owns_its_windows_by_process_name_and_keeps_its_alert() {
        let mut springboard = springboard_alert();
        springboard.root.children.push(keyboard());
        let snapshot = snapshot(&springboard);
        assert_eq!(snapshot.windows.len(), 2, "{:?}", snapshot.windows);
        for window in &snapshot.windows {
            assert_eq!(
                owner_name(&snapshot, window),
                Some("SpringBoard"),
                "window {}",
                window.id
            );
            assert!(!window.modal, "window {}", window.id);
        }
        let system = &snapshot.windows[1];
        assert_eq!(system.kind, WindowType::SYSTEM);
        assert!(
            holds(system, "label:Don’t Allow"),
            "the alert stays in SpringBoard's window, whose other content it covers"
        );
        let names = snapshot
            .strings
            .iter()
            .filter(|s| *s == "SpringBoard")
            .count();
        assert_eq!(names, 1, "interned once: {:?}", snapshot.strings);
    }

    #[test]
    fn an_applications_windows_have_no_owner() {
        let mut root = swiftui_alert();
        root.children.push(keyboard());
        let snapshot = snapshot(&read(root));
        assert_eq!(snapshot.windows.len(), 3);
        for window in &snapshot.windows {
            assert_eq!(window.owner, None, "window {}", window.id);
        }
    }

    #[test]
    fn every_window_says_it_sends_no_change_events() {
        let mut root = swiftui_alert();
        root.children.push(keyboard());
        let mut springboard = springboard_alert();
        springboard.root.children.push(keyboard());
        for snapshot in [snapshot(&read(root)), snapshot(&springboard)] {
            for window in &snapshot.windows {
                assert_eq!(window.emits_events, Some(false), "window {}", window.id);
            }
        }
    }

    #[test]
    fn the_keyboard_stays_above_an_alert_window() {
        let mut root = swiftui_alert();
        root.children.push(keyboard());
        let snapshot = snapshot(&read(root));
        let stack: Vec<(u32, i32, bool)> = snapshot
            .windows
            .iter()
            .map(|window| (window.id, window.layer, window.modal))
            .collect();
        assert_eq!(
            stack,
            [
                (4242 | KEYBOARD_WINDOW, 2, false),
                (4242 | ALERT_WINDOW, 1, true),
                (4242, 0, false),
            ]
        );
    }

    /// A scroll view with the identifier `list` at `frame`, whose frame's
    /// edges the runtime puts at `vertical` and `horizontal` of its content,
    /// and whose content shows in `visible`.
    fn scroller(
        automation_type: u64,
        class: &str,
        frame: [f64; 4],
        visible: [f64; 4],
        vertical: [f64; 2],
        horizontal: [f64; 2],
    ) -> Element {
        at(
            with(element(automation_type, class), |e| {
                e.identifier = Some("list".into());
                e.scroll_area = Some(ScrollArea {
                    vertical: Some(vertical),
                    horizontal: Some(horizontal),
                    visible_frame: Some(visible),
                });
            }),
            frame,
        )
    }

    /// The SwiftUI fixture's List as the runtime reported it on iOS 26.5: a
    /// collection view over the whole screen whose 200 rows of 52 points
    /// (10,400 in all) scroll under the status bar's 62 points and the tab
    /// bar's 83, which its visible frame leaves out.
    fn swiftui_list(vertical: [f64; 2]) -> Element {
        scroller(
            types::COLLECTION_VIEW,
            "SwiftUI.UpdateCoalescingCollectionView",
            [0.0, 0.0, 402.0, 874.0],
            [0.0, 62.0, 402.0, 729.0],
            vertical,
            [0.0, 1.0],
        )
    }

    /// The Expo fixture's List: a scroll view between the status bar and
    /// the tab bar over 200 rows of 48 points (9,600), without insets.
    fn expo_list(vertical: [f64; 2]) -> Element {
        scroller(
            types::SCROLL_VIEW,
            "RCTEnhancedScrollView",
            [0.0, 62.0, 402.0, 722.0],
            [0.0, 62.0, 402.0, 722.0],
            vertical,
            [0.0, 1.0],
        )
    }

    fn scroll_of(element: Element) -> Option<Scroll> {
        by_id(&snapshot_of(element), "list").scroll
    }

    fn percent(first: i32, last: i32) -> (Option<ScrollRange>, Option<ScrollPosition>) {
        (
            Some(ScrollRange {
                unit: ScrollUnit::PERCENT,
                min: 0,
                max: 100,
            }),
            Some(ScrollPosition { first, last }),
        )
    }

    #[test]
    fn a_list_at_its_top_scrolls_forward_only() {
        // At rest, the collection view's frame starts 62 points above its
        // content, under the status bar.
        let swiftui = scroll_of(swiftui_list([-0.005962, 0.078077])).expect("scroll semantics");
        assert_eq!(swiftui.axis, ScrollAxis::VERTICAL);
        assert_eq!(swiftui.flags, ScrollFlags::FORWARD);
        assert_eq!((swiftui.range, swiftui.position), percent(0, 7));
        let expo = scroll_of(expo_list([0.0, 0.075208])).expect("scroll semantics");
        assert_eq!(expo.axis, ScrollAxis::VERTICAL);
        assert_eq!(expo.flags, ScrollFlags::FORWARD);
        assert_eq!((expo.range, expo.position), percent(0, 8));
    }

    #[test]
    fn a_list_scrolled_down_scrolls_both_ways() {
        // 20 points down: the frame's top is still above the content, but
        // the visible frame's is not.
        let nudged = scroll_of(swiftui_list([-0.004038, 0.08])).expect("scroll semantics");
        assert_eq!(nudged.flags, ScrollFlags::BACK | ScrollFlags::FORWARD);
        assert_eq!(
            (nudged.range, nudged.position),
            percent(1, 7),
            "the position leaves 0 as soon as the start is out of view"
        );
        let expo = scroll_of(expo_list([0.002083, 0.077292])).expect("scroll semantics");
        assert_eq!(expo.flags, ScrollFlags::BACK | ScrollFlags::FORWARD);
        assert_eq!((expo.range, expo.position), percent(1, 8));
        let further = scroll_of(swiftui_list([0.03766, 0.121699])).expect("scroll semantics");
        assert_eq!(further.flags, ScrollFlags::BACK | ScrollFlags::FORWARD);
        assert_eq!((further.range, further.position), percent(4, 11));
    }

    #[test]
    fn a_list_at_its_end_scrolls_back_only() {
        // The frame's bottom is 83 points past the content, under the tab bar.
        let swiftui = scroll_of(swiftui_list([0.923942, 1.007981])).expect("scroll semantics");
        assert_eq!(swiftui.flags, ScrollFlags::BACK);
        assert_eq!((swiftui.range, swiftui.position), percent(93, 100));
        let expo = scroll_of(expo_list([0.924792, 1.0])).expect("scroll semantics");
        assert_eq!(expo.flags, ScrollFlags::BACK);
        assert_eq!((expo.range, expo.position), percent(92, 100));
    }

    #[test]
    fn content_that_fits_its_visible_frame_does_not_scroll() {
        // An alert's message: 72.33 points of text in 72 points of scroll view.
        let header = scroller(
            types::SCROLL_VIEW,
            "_UIInterfaceActionGroupHeaderScrollView",
            [41.0, 375.0, 320.0, 72.0],
            [41.0, 375.0, 320.0, 72.0],
            [0.0, 0.995392],
            [0.0, 1.0],
        );
        assert_eq!(scroll_of(header), None);
        let exact = scroller(
            types::SCROLL_VIEW,
            "UIScrollView",
            [41.0, 447.0, 320.0, 80.0],
            [41.0, 447.0, 320.0, 80.0],
            [0.0, 1.0],
            [0.0, 1.0],
        );
        assert_eq!(scroll_of(exact), None);
        // Three rows of 52 points under the SwiftUI list's insets.
        let short = swiftui_list([-62.0 / 156.0, 812.0 / 156.0]);
        assert_eq!(scroll_of(short), None);
    }

    #[test]
    fn content_taller_than_the_visible_frame_scrolls_though_the_frame_holds_it() {
        // 800 points of rows: less than the 874-point frame, more than the
        // 729 points between the bars.
        let list = swiftui_list([-62.0 / 800.0, 812.0 / 800.0]);
        let scroll = scroll_of(list).expect("scroll semantics");
        assert_eq!(scroll.flags, ScrollFlags::FORWARD);
        assert_eq!((scroll.range, scroll.position), percent(0, 91));
    }

    #[test]
    fn a_carousel_scrolls_horizontally() {
        let carousel = scroller(
            types::COLLECTION_VIEW,
            "UICollectionView",
            [0.0, 100.0, 402.0, 200.0],
            [0.0, 100.0, 402.0, 200.0],
            [0.0, 1.0],
            [0.5, 0.75],
        );
        let scroll = scroll_of(carousel).expect("scroll semantics");
        assert_eq!(scroll.axis, ScrollAxis::HORIZONTAL);
        assert_eq!(scroll.flags, ScrollFlags::BACK | ScrollFlags::FORWARD);
        assert_eq!((scroll.range, scroll.position), percent(50, 75));
    }

    #[test]
    fn content_that_scrolls_both_ways_names_no_axis() {
        let map = scroller(
            types::SCROLL_VIEW,
            "UIScrollView",
            [0.0, 0.0, 402.0, 874.0],
            [0.0, 0.0, 402.0, 874.0],
            [0.0, 0.5],
            [0.5, 1.0],
        );
        let scroll = scroll_of(map).expect("scroll semantics");
        assert_eq!(scroll.axis, ScrollAxis::UNKNOWN);
        assert_eq!(scroll.flags, ScrollFlags::BACK | ScrollFlags::FORWARD);
        assert_eq!((scroll.range, scroll.position), (None, None));
    }

    #[test]
    fn elements_without_a_scroll_area_have_no_scroll_semantics() {
        // What the runtime reports for an element that is no scroll area.
        let not_an_area = scroller(
            types::SCROLL_VIEW,
            "UIScrollView",
            [0.0, 0.0, 402.0, 874.0],
            [0.0, 0.0, 402.0, 874.0],
            [2147483647.0, 0.0],
            [2147483647.0, 0.0],
        );
        assert_eq!(scroll_of(not_an_area), None);
        let snapshot = snapshot(&read(login()));
        assert!(nodes(&snapshot).iter().all(|node| node.scroll.is_none()));
        // Without a visible frame, the whole frame shows content.
        let mut bare = expo_list([0.0, 0.075208]);
        bare.scroll_area.as_mut().unwrap().visible_frame = None;
        let scroll = scroll_of(bare).expect("scroll semantics");
        assert_eq!((scroll.range, scroll.position), percent(0, 8));
    }

    #[test]
    fn the_node_limit_truncates_and_says_so() {
        let mut limited = read(login());
        limited.limits.max_nodes = 4;
        let snapshot = snapshot(&limited);
        assert_eq!(snapshot.node_count, 4);
        assert_eq!(nodes(&snapshot).len(), 4);
        assert!(snapshot.truncated.contains(Truncation::NODES));
    }

    #[test]
    fn the_depth_limit_truncates_and_says_so() {
        let mut shallow = read(login());
        shallow.limits.max_depth = 2;
        let cut_short = snapshot(&shallow);
        assert!(cut_short.truncated.contains(Truncation::DEPTH));
        assert!(nodes(&cut_short).iter().all(|node| node.res_id.is_none()));

        let mut rejected = read(login());
        rejected.depth_cut = true;
        assert!(snapshot(&rejected).truncated.contains(Truncation::DEPTH));
    }

    #[test]
    fn withheld_children_mark_the_read_truncated() {
        let mut root = login();
        root.children[0].children_count = Some(5);
        let snapshot = snapshot(&read(root));
        assert!(snapshot.truncated.contains(Truncation::NODES));
    }

    #[test]
    fn limits_come_from_the_request_capped_at_the_protocol_depth() {
        let limits = Limits::from_params(&SnapshotParams {
            max_depth: Some(1000),
            ..SnapshotParams::default()
        });
        assert_eq!(limits.max_depth, MAX_NODE_DEPTH as u32);
        assert_eq!(limits.max_nodes, 10_000);
        assert_eq!(
            Limits::from_params(&SnapshotParams::default()),
            Limits::default()
        );
    }

    /// The container UIKit floats a navigation controller's bars in, at
    /// `frame`, typed `automation_type`: iOS 27 types it a toolbar named
    /// Toolbar, iOS 26.5 leaves it untyped and nameless. It holds a hosting
    /// view of its frame, then SwiftUI's views spanning the screen below the
    /// status bar and one with no area, and in that `bars`.
    fn floating_bar(
        automation_type: u64,
        identifier: Option<&str>,
        frame: [f64; 4],
        bars: Vec<Element>,
    ) -> Element {
        let inherited = |frame, children| {
            at(
                with(element(0, "SwiftUI._UIInheritedView"), |e| {
                    e.children = children
                }),
                frame,
            )
        };
        let host = at(
            with(element(0, "FloatingBarHostingView"), |e| {
                if !bars.is_empty() {
                    e.children = vec![inherited(
                        [0.0, 62.0, 402.0, 812.0],
                        vec![inherited([0.0, 62.0, 0.0, 0.0], bars)],
                    )];
                }
            }),
            frame,
        );
        at(
            with(element(automation_type, FLOATING_BAR_CLASS), |e| {
                e.identifier = identifier.map(str::to_owned);
                e.label = identifier.map(|_| "Toolbar".to_owned());
                e.children = vec![host];
            }),
            frame,
        )
    }

    /// A glass view a floating bar draws at `frame`, holding one button.
    fn glass(frame: [f64; 4], button: &str, button_frame: [f64; 4]) -> Element {
        at(
            with(element(0, "UIPlatformGlassInteractionView"), |e| {
                e.children = vec![at(
                    with(element(9, "_UIButtonBarButton"), |e| {
                        e.identifier = Some(format!("{}-button", button.to_lowercase()));
                        e.label = Some(button.to_owned());
                        e.traits = traits::BUTTON;
                    }),
                    button_frame,
                )]
            }),
            frame,
        )
    }

    /// A screen under iOS 27 as Calendar's read on CI's Simulator: a list
    /// row, then the floating bar container holding the Today and Inbox
    /// glass views, an empty container, and a sheet whose content holds an
    /// empty container of the sheet's frame.
    fn floating_bars_27() -> Element {
        let general = at(
            with(element(9, "SwiftUI.AccessibilityNode"), |e| {
                e.identifier = Some("general".into());
                e.label = Some("General".into());
                e.traits = traits::BUTTON;
            }),
            [16.0, 380.33, 370.0, 52.0],
        );
        let bars = floating_bar(
            24,
            Some("toolbar-main"),
            [0.0, 0.0, 402.0, 874.0],
            vec![
                glass(
                    [28.0, 798.0, 79.0, 48.0],
                    "Today",
                    [33.0, 803.0, 69.0, 38.0],
                ),
                glass(
                    [264.33, 798.0, 109.67, 48.0],
                    "Inbox",
                    [322.33, 803.0, 46.67, 38.0],
                ),
            ],
        );
        let empty = floating_bar(24, Some("toolbar-empty"), [0.0, 0.0, 402.0, 874.0], vec![]);
        let in_sheet = floating_bar(24, Some("toolbar-sheet"), [0.0, 62.0, 402.0, 812.0], vec![]);
        let window = with(element(2, "UIWindow"), |e| {
            e.children = vec![
                presenting(vec![general, bars, empty]),
                sheet(
                    dimming(Some(true)),
                    [0.0, 62.0, 402.0, 812.0],
                    vec![in_sheet],
                ),
            ]
        });
        with(element(1, "UIApplication"), |e| e.children = vec![window])
    }

    #[test]
    fn ios_27s_floating_bar_container_is_bounded_by_the_glass_it_draws() {
        let snapshot = snapshot(&read(floating_bars_27()));
        assert_eq!(
            window_ids(&snapshot),
            [4242 | SHEET_WINDOW, 4242],
            "the sheet still moves to a window of its own"
        );
        // The Today and Inbox glass views, from 28 to 374 points across and
        // 798 to 846 down, at 3 pixels a point.
        let bars = by_id(&snapshot, "toolbar-main");
        assert_eq!(class(&snapshot, bars), "XCUIElementTypeToolbar");
        assert_eq!(bars.desc.as_deref(), Some("Toolbar"));
        assert_eq!(bars.bounds, Bounds::new(84, 2394, 1122, 2538));
        assert!(bars.flags.contains(NodeFlags::VISIBLE));
        // A container that draws nothing covers nothing, in the sheet too.
        for empty in ["toolbar-empty", "toolbar-sheet"] {
            let node = by_id(&snapshot, empty);
            assert_eq!(node.bounds, Bounds::default(), "{empty}");
            assert!(!node.flags.contains(NodeFlags::VISIBLE), "{empty}");
        }
        // What it holds and what it floats over keep their frames.
        assert_eq!(
            by_id(&snapshot, "today-button").bounds,
            Bounds::new(99, 2409, 306, 2523)
        );
        assert_eq!(
            by_id(&snapshot, "general").bounds,
            Bounds::new(48, 1141, 1158, 1297)
        );
    }

    #[test]
    fn ios_26s_floating_bar_container_and_the_toolbar_in_it_keep_their_frames() {
        // iOS 26.5 leaves the container untyped and types the bar inside it,
        // at the bar's frame, 86 points at the bottom of the screen.
        let toolbar = at(
            with(element(24, "SwiftUI._UIInheritedView"), |e| {
                e.identifier = Some("Toolbar".into());
                e.label = Some("Toolbar".into());
                e.children = vec![glass(
                    [28.0, 798.0, 346.0, 48.0],
                    "Search",
                    [28.0, 808.0, 346.0, 28.0],
                )];
            }),
            [0.0, 788.0, 402.0, 86.0],
        );
        let container = with(
            floating_bar(0, None, [0.0, 0.0, 402.0, 874.0], vec![]),
            |e| e.children[0].children = vec![toolbar],
        );
        let root = with(element(1, "UIApplication"), |e| {
            e.children = vec![with(element(2, "UIWindow"), |e| {
                e.children = vec![container]
            })]
        });
        let snapshot = snapshot(&read(root));
        let container = nodes(&snapshot)
            .into_iter()
            .find(|node| class(&snapshot, node) == FLOATING_BAR_CLASS)
            .expect("the container is listed");
        assert_eq!(container.bounds, Bounds::new(0, 0, 1206, 2622));
        let toolbar = by_id(&snapshot, "Toolbar");
        assert_eq!(class(&snapshot, toolbar), "XCUIElementTypeToolbar");
        assert_eq!(toolbar.bounds, Bounds::new(0, 2364, 1206, 2622));
    }

    #[test]
    fn the_outline_shows_each_element_as_the_runtime_gave_it() {
        let row = at(
            with(element(75, "UICollectionViewCell"), |e| {
                e.identifier = Some("row-1".into());
                e.label = Some("Row 1".into());
                e.traits = traits::BUTTON;
            }),
            [0.0, 62.0, 402.0, 44.33],
        );
        let field = with(element(49, "UITextField"), |e| {
            e.frame = None;
            e.placeholder = Some("Title".into());
            e.value = Some("Title".into());
        });
        let list = with(element(32, "UICollectionView"), |e| {
            e.children_count = Some(3);
            e.children = vec![row, field];
        });
        let root = with(element(1, "UIApplication"), |e| {
            e.label = Some("FixtureSwiftUI".into());
            e.children_count = Some(1);
            e.children = vec![list];
        });
        assert_eq!(
            outline(&root),
            "type 1 class \"UIApplication\" label \"FixtureSwiftUI\" frame [0, 0, 402, 874] children 1 of 1\n\
             \x20 type 32 class \"UICollectionView\" frame [0, 0, 402, 874] children 2 of 3\n\
             \x20   type 75 class \"UICollectionViewCell\" id \"row-1\" label \"Row 1\" traits 0x1 frame [0, 62, 402, 44.33] children 0\n\
             \x20   type 49 class \"UITextField\" value \"Title\" placeholder \"Title\" children 0\n"
        );
    }

    #[test]
    fn xcui_element_types_are_named_both_ways() {
        assert_eq!(xcui_element_type_name(9), Some("Button"));
        assert_eq!(xcui_element_type_name(48), Some("StaticText"));
        assert_eq!(xcui_element_type_name(83), None);
        assert_eq!(xcui_element_type("SecureTextField"), Some(50));
        assert_eq!(xcui_element_type("Nothing"), None);
    }
}
