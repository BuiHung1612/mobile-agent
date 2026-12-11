//! The driver traits: lifecycle, input, frames and tree. They carry no Apple
//! types, so the daemon can hold the driver behind them and adapt it to the
//! mirror's backend traits (`mirror::backend`), which it satisfies: the
//! tree read returns the protocol's snapshot payload.
//!
//! Every method names its device with `target`: a UDID, or a name that exactly
//! one device has.

use std::path::Path;
use std::time::Duration;

use crate::cadence::Cadence;
use crate::error::Result;
use crate::frames::FrameStream;
use crate::model::{
    BootReport, Button, DeviceInfo, Dispatch, FrameOptions, Gesture, InputStatus, Key,
    LaunchOptions, Launched, Point, Screenshot, ScreenshotOptions, Swipe, TargetStatus, TextEntry,
    TextMethod,
};
use crate::tree::{ForegroundTree, TreeOptions};
use crate::web::PageText;

/// Lists Simulators and drives their lifecycle (simulator-driver spec,
/// "Simulator discovery and lifecycle").
pub trait Lifecycle {
    /// Every device of the default set, with its identifier, name, runtime
    /// and state.
    fn devices(&self) -> Result<Vec<DeviceInfo>>;

    /// Boots the device and returns once it is usable. The device outlives
    /// this process, as with `simctl boot`.
    fn boot(&self, target: &str) -> Result<BootReport>;

    /// Shuts the device down; a device already shut down is left alone.
    fn shutdown(&self, target: &str) -> Result<()>;

    /// Installs the application bundle at `app`.
    fn install(&self, target: &str, app: &Path) -> Result<()>;

    /// Launches an installed application with the given arguments and
    /// environment and returns its process identifier.
    fn launch(&self, target: &str, bundle_id: &str, options: &LaunchOptions) -> Result<Launched>;

    /// Opens `url` as `simctl openurl` does: the app that registered its
    /// scheme, or the system's handler, takes it. SpringBoard's `Open in`
    /// alert may stand in front of the result.
    fn open_url(&self, target: &str, url: &str) -> Result<()>;

    /// Terminates the application; one that is not running is left alone.
    fn terminate(&self, target: &str, bundle_id: &str) -> Result<()>;

    /// The device and what the driver has open on it.
    fn status(&self, target: &str) -> Result<TargetStatus>;
}

/// Frames from the display surface and screenshots on demand (simulator-driver
/// spec, "Frames and screenshots"; design D7).
pub trait Frames {
    /// Subscribes to the display: the frame on screen now, then one each time
    /// the display's pixels change, up to `options.max_fps` a second. Nothing
    /// arrives while the display is static.
    fn frames(&self, target: &str, options: &FrameOptions) -> Result<FrameStream>;

    /// A JPEG of the display as it is now.
    fn screenshot(&self, target: &str, options: &ScreenshotOptions) -> Result<Screenshot>;
}

/// Touches, hardware buttons and keys (simulator-driver spec, "Input
/// actions"). Points are in iOS points on the upright screen.
pub trait Input {
    /// A tap: touch down and up at once, which S3 found enough.
    fn tap(&self, target: &str, point: Point) -> Result<Dispatch>;

    /// A touch held for `hold`, a long press when the hold is long enough.
    fn press(&self, target: &str, point: Point, hold: Duration) -> Result<Dispatch>;

    /// A one-finger drag whose duration sets its velocity.
    fn swipe(&self, target: &str, swipe: &Swipe) -> Result<Dispatch>;

    /// A gesture of one or two fingers, such as a pinch.
    fn gesture(&self, target: &str, gesture: &Gesture) -> Result<Dispatch>;

    /// A short press of a hardware button.
    fn button(&self, target: &str, button: Button) -> Result<Dispatch>;

    /// A key press, with its modifiers held around it.
    fn key(&self, target: &str, key: Key) -> Result<Dispatch>;

    /// Enters `text` into the focused field and reports how, typing its keys
    /// at the native cadence.
    fn type_text(&self, target: &str, text: &str, method: TextMethod) -> Result<TextEntry> {
        self.type_text_at(target, text, method, Cadence::NATIVE)
    }

    /// Enters `text` into the focused field and reports how, typing its keys
    /// `cadence` apart; a paste has no keys to pace.
    fn type_text_at(
        &self,
        target: &str,
        text: &str,
        method: TextMethod,
        cadence: Cadence,
    ) -> Result<TextEntry>;

    /// Opens the device's input session, as its first input would, without
    /// sending any input: dtuhidd gets its activation probe (spike S3), and
    /// input sent once it answers waits for nothing. Waits up to `wait` for
    /// the transport to activate and reports the session, whose
    /// `activation` is still `None` when the wait ran out first; the
    /// activation then completes on its own. A session already open is
    /// kept, and Indigo needs no activation.
    fn open_input(&self, target: &str, wait: Duration) -> Result<InputStatus>;
}

/// The accessibility tree of whatever owns the foreground (simulator-driver
/// spec, "Foreground tree read"; design D6).
pub trait Tree {
    /// Reads the tree of the process that owns the foreground: the
    /// application, or system UI such as a permission alert, which the result
    /// says. The first read of a target spawns the reader into it; when the
    /// reader cannot run, the host translator reads instead and the result
    /// is marked degraded.
    fn snapshot(&self, target: &str, options: &TreeOptions) -> Result<ForegroundTree>;
}

/// The device's general pasteboard.
pub trait Clipboard {
    /// Puts `text` on the pasteboard as plain text, which every user
    /// application may then paste.
    fn set_clipboard(&self, target: &str, text: &str) -> Result<()>;
}

/// A web page's content, which the accessibility tree does not carry.
pub trait Web {
    /// The text of the web page in front, Safari's or an inspectable web
    /// view's, through the Simulator's Web Inspector.
    fn page_text(&self, target: &str) -> Result<PageText>;
}
