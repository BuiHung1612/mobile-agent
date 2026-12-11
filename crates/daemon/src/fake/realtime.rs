//! Runs the mirror's scripted [`FakeTarget`] in real time.
//!
//! The fake target keeps its own clock, which moves only when told to. Here
//! every call first advances it to the system clock, so the mirror's waits,
//! polls and settle windows take real time, as they do on a device. Input
//! goes to the fake target, which records it, and to a [`Device`], whose new
//! screen the target then shows, after the target's latency, with a window
//! event on Android and, on targets with frames, a frame. A move to another
//! screen animates: its frames change every 16 ms for 96 ms before the
//! final one, as a transition does, while the tree changes at its start.
//! The Anim tab's spinner turns until the change that stops it shows.
//! The frame stream can start some time after the attach, as an emulator's
//! does once its subscription is up: frames captured before are never
//! delivered, and the first one delivered shows the screen as it is then.
//! A fixture app whose process starts can show a launch splash first,
//! input can wait for an input session that activates some time after it
//! starts, as a Simulator's does, and detaching can take time, as stopping
//! the Android agent does: the last part dropped waits it out. The fixture's
//! list can glide on after a stroke whose finger lifts moving, as far and as
//! long as the platform's fling carries it, the finger's speed its release
//! velocity, a frame and the tree showing each move; a tap on the list while
//! it glides stops it there and reaches nothing under it.
//! Text whose method the target may choose goes in whole, unless the typing
//! mode types it key by key as a Simulator does. A keyboard can come up some
//! time after a field took the focus, shown then with a frame, and the
//! placeholder app's layout moves its submit button above the keyboard some
//! time after that, in no frame. The placeholder app's menu opens in steps,
//! each shown with a frame some time after the one before. A fake iPhone's
//! runner can lose its connection some time after the attach, its restart
//! failing: its tree reads and input then fail `disconnected`. It can stall
//! too: the tree read or text entry that meets the stall fails as the
//! physical driver fails it, `runner_stalled` at the first stall and
//! `disconnected` from the second.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mirror::backend::{
    Backend, BackendError, Clock, EncodeRequest, EventStream, FrameMeta, FrameSource, Input,
    InputAck, InputSink, ReadRequest, Release, StreamItem, Timed, TreeRead, TreeSource,
};
use mirror::testing::{FakeTarget, Step};
use mirror::{MirrorConfig, SlowFrames};
use protocol::event::{EventPayload, WindowChange, WindowChangeKind};
use protocol::message::{Rotation, TextMethod};

use super::app::{self, Device, Entry};
use super::tree::{self, Win};
use super::{FakeRunner, Lists, Timing, Typing};
use crate::devices::CAPTURE_INTERVAL;
#[cfg(feature = "ios")]
use crate::devices::ios::{self as device, Facts};
#[cfg(feature = "ios")]
use crate::driver::TargetReport;
use crate::driver::{
    AppControl, Attachment, DriverError, FixedScreen, InputNotes, InputSession, Launch, Launched,
    Platform, Report, Size,
};

/// How often the event stream looks for items while it waits.
const POLL: Duration = Duration::from_millis(2);

/// How often the spinning Anim tab and a transition produce a frame: about
/// 60 fps.
const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// How long a move to another screen animates.
const TRANSITION: Duration = Duration::from_millis(96);

/// The base of the spinner's frame hashes.
const SPINNER: u64 = 0xa11a_0000_0000_0000;

/// The fake device's app window, which window events name.
const APP_WINDOW: u32 = 1;

/// The longest text that typing modes which type keys type key by key, as
/// the Simulator driver's `TextMethod::Auto` does; longer text is pasted.
const KEYBOARD_LIMIT: usize = 32;

/// The pause between two keys the fields take under [`Typing::Late`]:
/// React Native's cadence, at which the Simulator driver types the fields
/// of a React Native screen (`simulator::Cadence::REACT_NATIVE`).
const LATE_KEY_GAP: Duration = Duration::from_millis(60);

/// How long the keys of `text`, entered as `method` asks, take to type under
/// `typing`: [`LATE_KEY_GAP`] between two keys under [`Typing::Late`] when
/// they go in as keys, nothing otherwise.
fn typing_time(method: TextMethod, text: &str, typing: Typing) -> Duration {
    let keys = text.chars().count().saturating_sub(1);
    match entry(method, text, typing) {
        Entry::Keys { .. } if typing == Typing::Late => LATE_KEY_GAP * keys as u32,
        _ => Duration::ZERO,
    }
}

/// How long after a launch that brought a running app forward from the
/// launcher the launcher takes the front back, when the device's home
/// returns say it does: a model of a Simulator's go-home animation ending
/// after a launch that came while it ran, which left the home screen in
/// front (action-verdicts, task 2.4), not a measured span; shorter than the
/// settle after the launch, which so sees the launcher come back.
pub(crate) const HOME_RETURN: Duration = Duration::from_millis(150);

/// How long after a tap answered SpringBoard's prompt on a fake Simulator the
/// app takes the front back (pass-4-fixes, design D6): a model of iOS's
/// alert dismissal, during which the Simulator's reader reads SpringBoard
/// holding nothing, the alert gone and the app not yet active, as CI's
/// iOS 27.0 Simulator showed after Calendar's location alert, not a
/// measured span; longer than the re-read after the tap and the snapshot's
/// catch-up after it, which so read SpringBoard.
pub(crate) const PROMPT_LEAVING: Duration = Duration::from_millis(400);

/// How long after the keyboard came up the placeholder app's layout moves
/// its submit button above it, as React Native moves a view out of the
/// keyboard's way once the keyboard has shown. The move shows in no frame
/// (see [`Change::Layout`]).
const LIFT: Duration = Duration::from_millis(50);

/// A list gliding on after a stroke whose finger lifted moving.
#[derive(Clone, Copy, Debug)]
struct Glide {
    /// Where the stroke came down, on the list the glide moves.
    at: (f64, f64),
    /// When the glide starts: as the stroke shows, after the latency.
    from: Instant,
    /// How far it carries the list, in points, positive the way a finger
    /// moving up carries the content.
    distance: f64,
    /// How long it lasts.
    time: Duration,
    /// How far it has carried the list so far.
    done: f64,
    /// When it last moved the list.
    moved: Option<Instant>,
}

/// How a fake target's frames come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frames {
    /// No frame source, as on an Android device (design D7).
    None,
    /// A stream, as an emulator's controller or a Simulator's display.
    Stream,
    /// Screenshots polled at a physical iPhone's rate (design D23), or,
    /// unless `subscribed`, a phone whose screenshots could not be
    /// subscribed to, which has no frame source.
    Screenshots { subscribed: bool },
}

impl Frames {
    /// Whether the target has a frame source.
    fn any(self) -> bool {
        matches!(
            self,
            Frames::Stream | Frames::Screenshots { subscribed: true }
        )
    }
}

/// How text entered as `method` asks reaches a field under `typing`: keys
/// add to what the field holds; text whose method the target may choose is
/// typed key by key in its place when `typing` types keys and it is short
/// enough, else it goes in whole, as direct text does.
fn entry(method: TextMethod, text: &str, typing: Typing) -> Entry {
    let typed = typing.types_keys() && text.chars().count() <= KEYBOARD_LIMIT;
    if method == TextMethod::KEYS {
        Entry::Keys { replace: false }
    } else if method == TextMethod::AUTO && typed {
        Entry::Keys { replace: true }
    } else {
        Entry::Whole
    }
}

struct Shared {
    target: FakeTarget,
    device: Mutex<Device>,
    visual: Mutex<Visual>,
    /// Whether the target produces frames; Android devices do not (D7).
    frames: bool,
    /// How long a change takes to show, as a slow app or device takes.
    latency: Duration,
    /// When the frame stream starts, when it starts after the attach.
    frames_from: Option<Instant>,
    /// How long a fixture app shows its launch splash when its process
    /// starts.
    splash: Duration,
    /// How long the input session takes to activate once started.
    activation: Duration,
    session: Mutex<Session>,
    /// How long detaching takes.
    stop: Duration,
    /// How long each read of the tree takes.
    read_cost: Duration,
    /// The reads of the tree the target was asked for, counted with those
    /// of the other targets of the driver that attached it.
    reads: Arc<AtomicUsize>,
    /// How the list moves under a stroke.
    lists: Lists,
    /// The glide under way, if any.
    glide: Mutex<Option<Glide>>,
    /// How the fields take text whose method the target may choose.
    typing: Typing,
    /// When the keyboard that is coming up comes up.
    keyboard_due: Mutex<Option<Instant>>,
    /// When the placeholder app's layout moves its submit button above the
    /// keyboard, once the keyboard is up.
    lift_due: Mutex<Option<Instant>>,
    /// When the launcher takes the front back from an app a launch brought
    /// forward from it.
    home_due: Mutex<Option<Instant>>,
    /// When the placeholder app's opening menu takes its next step.
    menu_due: Mutex<Option<Instant>>,
    /// When the app takes the front back from SpringBoard once the prompt a
    /// tap answered has left.
    leave_due: Mutex<Option<Instant>>,
    /// Frames the event stream delivered.
    delivered: AtomicU64,
    /// For a fake iPhone, its screenshots: when the captures started and
    /// their interval, frames showing only at captures; `None` for a
    /// stream. Its frames off, the screenshots could not be subscribed to.
    captures: Option<Captures>,
    /// For a fake iPhone, the runner its attach started.
    runner: Option<FakeRunner>,
    /// For a fake iPhone, the stalls of its runner a tree read or text
    /// entry met so far.
    // Read only by the iPhone driver's status report, which a daemon built
    // without that driver does not have.
    #[cfg_attr(not(feature = "ios"), allow(dead_code))]
    stalls_met: Mutex<u32>,
    /// When the target was attached.
    attached_at: Instant,
}

/// A fake iPhone's screenshots.
#[derive(Clone, Copy)]
struct Captures {
    from: Instant,
    every: Duration,
    // Read only by the iPhone driver's status report, which a daemon built
    // without that driver does not have.
    #[cfg_attr(not(feature = "ios"), allow(dead_code))]
    subscribed: bool,
}

impl Captures {
    /// The capture at or after `at`.
    fn at_or_after(self, at: Instant) -> Instant {
        let since = at.saturating_duration_since(self.from).as_nanos();
        let every = self.every.as_nanos().max(1);
        let n = u32::try_from(since.div_ceil(every)).unwrap_or(u32::MAX);
        self.from + self.every * n
    }

    /// The capture at or before `at`.
    fn at_or_before(self, at: Instant) -> Instant {
        let since = at.saturating_duration_since(self.from).as_nanos();
        let every = self.every.as_nanos().max(1);
        let n = u32::try_from(since / every).unwrap_or(u32::MAX);
        self.from + self.every * n
    }
}

impl Drop for Shared {
    /// The target is detached once every part of it is dropped, which takes
    /// the stop time on the thread that drops the last one, as the Android
    /// agent's stop takes its time on the thread that detaches the target.
    /// A fake iPhone's runner is released, but one whose connection was
    /// lost, which stays on the phone.
    fn drop(&mut self) {
        if let Some(runner) = &self.runner {
            runner.release(self.lost().is_some());
        }
        if !self.stop.is_zero() {
            std::thread::sleep(self.stop);
        }
    }
}

/// The input session: started by the first input, or ahead of it.
#[derive(Default)]
struct Session {
    started: Option<Instant>,
    /// Whether it started ahead of any input, so the next input is its
    /// first.
    ahead: bool,
    /// How long the last input waited for the session to activate: some
    /// time, none at all for the first input of a session started ahead.
    waited: Option<Duration>,
}

/// What the frames show.
#[derive(Default)]
struct Visual {
    /// The hash of the screen shown last, as its final frame has it.
    screen: u64,
    /// The transition running, if any.
    transition: Option<Transition>,
    /// When the last frame was produced.
    last: Option<Instant>,
    /// Frames produced so far, to give each its own hash.
    count: u64,
    /// Whether a frame stream that starts after the attach has delivered
    /// its first frame.
    started: bool,
    /// Whether the screen shown has the Anim tab's spinner turning.
    spinning: bool,
    /// Whether the spinner turns on each screen a change is still to show,
    /// with when it shows, oldest first: the display shows the spinner as
    /// it was until the change that starts or stops it shows, after the
    /// latency, as a device's display shows the screen before an input
    /// until the input's effect comes.
    spins: VecDeque<(Instant, bool)>,
}

#[derive(Clone, Copy)]
struct Transition {
    from: Instant,
    until: Instant,
}

/// How a screen changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// Within the screen: text, a toggle, a scroll position.
    Content,
    /// To another screen, which animates.
    Screen,
    /// Within the screen, a view the layout moved, which the target shows
    /// without an event and in no frame the mirror takes in before its next
    /// read: the production-app smoke test's submit button, which the keyboard
    /// moved up while the replica kept its old bounds, the frame-driven
    /// re-read not yet due (design D32).
    Layout,
}

/// A hash for the `n`th frame derived from `base`, never `base` itself.
fn mix(base: u64, n: u64) -> u64 {
    base ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// What a fake iPhone's tree reads and input fail with once its runner's
    /// connection was lost: the physical driver's `disconnected` for a
    /// runner whose connection fell silent and whose restart failed.
    fn lost(&self) -> Option<BackendError> {
        let runner = self.runner.as_ref()?;
        let after = runner.lost?;
        (Instant::now() >= self.attached_at + after).then(|| {
            BackendError::new(
                protocol::code::DISCONNECTED,
                format!(
                    "iOS device {} is disconnected, its connection was lost (the runner's \
                     connection closed before it answered (the agent is disconnected (nothing \
                     arrived from the other side for 3.0 s)); starting it again failed); plug it \
                     in again over USB, unlocked, and attach again, which starts over",
                    runner.target
                ),
            )
        })
    }

    /// What a fake iPhone's tree read or text entry, which go through its
    /// runner, fails with once the runner was stalled since the call before:
    /// the physical driver's `runner_stalled`, which can be repeated, at
    /// the first stall, its runner started again; from the second on, the
    /// session failed as a runner that died again after its restart, which
    /// the adapter reports as `disconnected`.
    #[cfg(not(feature = "ios"))]
    fn stalled(&self) -> Option<BackendError> {
        // Only a fake iPhone has a runner, and a daemon built without the
        // iPhone driver has none.
        None
    }

    #[cfg(feature = "ios")]
    fn stalled(&self) -> Option<BackendError> {
        let runner = self.runner.as_ref()?;
        let stalls = runner.stalls();
        let mut met = lock(&self.stalls_met);
        if stalls > *met {
            *met += 1;
        } else if *met < 2 {
            return None;
        }
        let cause = "2 calls in a row were answered deadline_exceeded or busy, with no other \
                     answer between them";
        let error = if *met == 1 {
            ios::Error::RunnerStalled {
                target: runner.target.clone(),
                method: "text_set".to_owned(),
                cause: cause.to_owned(),
            }
        } else {
            ios::Error::RunnerDied {
                target: runner.target.clone(),
                cause: format!("it stalled: {cause}, after it was started again once"),
            }
        };
        Some(device::error(&error))
    }

    /// Advances the fake clock to the system clock and returns the time.
    fn sync(&self) -> Instant {
        let fake = self.target.clock().now();
        let real = Instant::now();
        if real > fake {
            self.target.advance(real - fake);
        }
        let now = real.max(fake);
        self.start_frames(now);
        self.animate(now);
        self.raise(now);
        self.lift(now);
        self.return_home(now);
        self.leave(now);
        self.unfold(now);
        self.glide_on(now);
        now
    }

    /// Takes the placeholder app's opening menu's next step once it is due,
    /// showing it as any change within the screen shows, with a frame.
    fn unfold(&self, now: Instant) {
        let due = *lock(&self.menu_due);
        if due.is_none_or(|due| now < due) {
            return;
        }
        *lock(&self.menu_due) = None;
        let mut device = lock(&self.device);
        if device.unfold_menu() {
            self.show_after(&device, Change::Content, Duration::ZERO);
            self.follow(&device, Duration::ZERO);
        }
    }

    /// Moves a gliding list on to where its glide has carried it by now, a
    /// frame interval at least after its last move, showing it as any
    /// change within the screen shows, with a frame; the glide ends at its
    /// time, or once the list goes no further, at an end or off the screen.
    fn glide_on(&self, now: Instant) {
        let mut slot = lock(&self.glide);
        let Some(glide) = slot.as_mut() else {
            return;
        };
        if now < glide.from
            || glide
                .moved
                .is_some_and(|moved| now < moved + FRAME_INTERVAL)
        {
            return;
        }
        let elapsed = now - glide.from;
        let reached = glide.distance * app::glided(elapsed, glide.time);
        let by = reached - glide.done;
        glide.done = reached;
        glide.moved = Some(now);
        let at = glide.at;
        if elapsed >= glide.time {
            *slot = None;
        }
        drop(slot);
        let mut device = lock(&self.device);
        if device.glide(at, by) {
            self.show_after(&device, Change::Content, Duration::ZERO);
        } else if by != 0.0 {
            *lock(&self.glide) = None;
        }
    }

    /// Brings up the keyboard that was coming once it is due, showing it as
    /// any change within the screen shows, with a frame.
    fn raise(&self, now: Instant) {
        let due = *lock(&self.keyboard_due);
        if due.is_none_or(|due| now < due) {
            return;
        }
        *lock(&self.keyboard_due) = None;
        let mut device = lock(&self.device);
        if device.raise_keyboard() {
            self.show_after(&device, Change::Content, Duration::ZERO);
            self.follow(&device, Duration::ZERO);
        }
    }

    /// Puts the launcher back in front once its return is due, showing it as
    /// a move to another screen.
    fn return_home(&self, now: Instant) {
        let due = *lock(&self.home_due);
        if due.is_none_or(|due| now < due) {
            return;
        }
        *lock(&self.home_due) = None;
        let mut device = lock(&self.device);
        if device.return_home() {
            self.show_after(&device, Change::Screen, Duration::ZERO);
            self.follow(&device, Duration::ZERO);
        }
    }

    /// Gives the app the front back from SpringBoard once the prompt a tap
    /// answered has left, showing it as a move to another screen.
    fn leave(&self, now: Instant) {
        let due = *lock(&self.leave_due);
        if due.is_none_or(|due| now < due) {
            return;
        }
        *lock(&self.leave_due) = None;
        let mut device = lock(&self.device);
        if device.end_leaving() {
            self.show_after(&device, Change::Screen, Duration::ZERO);
            self.follow(&device, Duration::ZERO);
        }
    }

    /// Moves the placeholder app's submit button above the keyboard once
    /// the move is due, showing it as a layout change.
    fn lift(&self, now: Instant) {
        let due = *lock(&self.lift_due);
        if due.is_none_or(|due| now < due) {
            return;
        }
        *lock(&self.lift_due) = None;
        let mut device = lock(&self.device);
        if device.lift() {
            self.show_after(&device, Change::Layout, Duration::ZERO);
        }
    }

    /// Schedules what follows a change shown `delay` from now: a keyboard
    /// that is coming up comes up as long after the focus as its slide says,
    /// the placeholder app's layout moves its submit button [`LIFT`] after
    /// the keyboard came up, its opening menu takes its next step as long
    /// after the step before as the menu says, the launcher takes the
    /// front back [`HOME_RETURN`] after a launch it returns from, and the
    /// app [`PROMPT_LEAVING`] after a tap answered SpringBoard's prompt.
    fn follow(&self, device: &Device, delay: Duration) {
        let now = self.target.clock().now();
        let mut leave = lock(&self.leave_due);
        *leave = if device.leaving() {
            leave.or(Some(now + delay + PROMPT_LEAVING))
        } else {
            None
        };
        drop(leave);
        let mut menu = lock(&self.menu_due);
        *menu = device
            .menu_coming()
            .and_then(|after| menu.or(Some(now + delay + after)));
        drop(menu);
        let mut home = lock(&self.home_due);
        *home = if device.return_pending() {
            home.or(Some(now + delay + HOME_RETURN))
        } else {
            None
        };
        drop(home);
        let mut keyboard = lock(&self.keyboard_due);
        *keyboard = device
            .keyboard_coming()
            .and_then(|after| keyboard.or(Some(now + delay + after)));
        let mut lift = lock(&self.lift_due);
        *lift = if device.lift_pending() {
            lift.or(Some(now + delay + LIFT))
        } else {
            None
        };
    }

    /// Delivers the first frame of a frame stream that starts after the
    /// attach, once it starts: the screen shown then.
    fn start_frames(&self, now: Instant) {
        let Some(from) = self.frames_from else {
            return;
        };
        if !self.frames || now < from {
            return;
        }
        let mut visual = lock(&self.visual);
        if visual.started {
            return;
        }
        visual.started = true;
        drop(visual);
        let shown = hash(&self.target.screen());
        self.target.after(Duration::ZERO, Step::Frame(shown));
    }

    /// Whether `item` is a frame captured before the frame stream started,
    /// which the stream never delivers.
    fn withheld(&self, item: &Timed<StreamItem>) -> bool {
        match (&item.item, self.frames_from) {
            (StreamItem::Frame(meta), Some(from)) => meta.at < from,
            _ => false,
        }
    }

    /// The next frame, once a frame interval has passed, or for a fake
    /// iPhone at its next capture: a transition's, ending with the screen's
    /// final frame, or the turning spinner's.
    fn animate(&self, now: Instant) {
        if !self.frames {
            return;
        }
        let mut visual = lock(&self.visual);
        while let Some(&(at, spinning)) = visual.spins.front()
            && at <= now
        {
            visual.spinning = spinning;
            visual.spins.pop_front();
        }
        let spinning = visual.spinning;
        let shown = match self.captures {
            Some(captures) => {
                let capture = captures.at_or_before(now);
                if visual.last.is_some_and(|last| capture <= last) {
                    return;
                }
                capture
            }
            None if visual.last.is_some_and(|last| now < last + FRAME_INTERVAL) => return,
            None => now,
        };
        let hash = match visual.transition {
            Some(transition) if now < transition.from => return,
            Some(transition) if now >= transition.until => {
                visual.transition = None;
                visual.screen
            }
            Some(_) => {
                visual.count += 1;
                mix(visual.screen, visual.count)
            }
            None if spinning => {
                visual.count += 1;
                mix(SPINNER, visual.count)
            }
            None => return,
        };
        visual.last = Some(shown);
        self.target.after(Duration::ZERO, Step::Frame(hash));
    }

    /// How long from now until the frame that shows a change `delay` from
    /// now: then on a stream, at the next capture on a fake iPhone.
    fn frame_delay(&self, delay: Duration) -> Duration {
        match self.captures {
            Some(captures) => {
                let now = self.target.clock().now();
                captures
                    .at_or_after(now + delay)
                    .saturating_duration_since(now)
            }
            None => delay,
        }
    }

    /// Shows the device's screen after the latency: the tree, on Android a
    /// window event, and a frame, the first of a transition when `change`
    /// moved to another screen.
    fn show(&self, device: &Device, change: Change) {
        self.show_after(device, change, self.latency);
    }

    /// Shows the device's screen after `delay`.
    fn show_after(&self, device: &Device, change: Change, delay: Duration) {
        self.show_windows(&device.windows(), device, change, delay);
    }

    /// Shows `windows` on the device after `delay`.
    fn show_windows(&self, windows: &[Win], device: &Device, change: Change, delay: Duration) {
        let read = read(windows, device);
        let hash = hash(&read);
        if self.frames {
            let at = self.target.clock().now() + delay;
            lock(&self.visual).spins.push_back((at, device.animating()));
        }
        self.target.after(delay, Step::Show(read));
        if change == Change::Layout {
            // The final frame shows it, whenever one comes next.
            lock(&self.visual).screen = hash;
            return;
        }
        if device.kit.platform == Platform::Android {
            self.target.after(
                delay,
                Step::Event(EventPayload::Window(WindowChange {
                    change: WindowChangeKind::STATE,
                    window: APP_WINDOW,
                })),
            );
        }
        if !self.frames {
            return;
        }
        let mut visual = lock(&self.visual);
        visual.screen = hash;
        let shown = self.frame_delay(delay);
        let first = match change {
            Change::Content | Change::Layout => {
                visual.transition = None;
                hash
            }
            Change::Screen => {
                let from = self.target.clock().now() + delay;
                visual.transition = Some(Transition {
                    from,
                    until: from + TRANSITION,
                });
                visual.last = Some(self.target.clock().now() + shown);
                visual.count += 1;
                mix(hash, visual.count)
            }
        };
        if self.captures.is_some() {
            visual.last = Some(self.target.clock().now() + shown);
        }
        self.target.after(shown, Step::Frame(first));
    }

    /// Starts the input session if it has not started; says how long input
    /// arriving now waits for it to activate, `None` when not at all.
    fn enter_session(&self) -> Option<Duration> {
        if self.activation.is_zero() {
            return None;
        }
        let now = Instant::now();
        let mut session = lock(&self.session);
        let started = *session.started.get_or_insert(now);
        let first = std::mem::take(&mut session.ahead);
        let wait = (started + self.activation)
            .checked_duration_since(now)
            .filter(|wait| !wait.is_zero());
        session.waited = wait.or(first.then_some(Duration::ZERO));
        wait
    }
}

fn read(windows: &[Win], device: &Device) -> TreeRead {
    tree::tree_read(windows, device.kit.scale(), device.kit.backend())
}

fn hash(read: &TreeRead) -> u64 {
    let mut hasher = DefaultHasher::new();
    format!("{read:?}").hash(&mut hasher);
    hasher.finish()
}

/// What the fake input session tells the daemon.
struct FakeSession(Arc<Shared>);

impl InputSession for FakeSession {
    fn start(&mut self) -> Result<(), DriverError> {
        let mut session = lock(&self.0.session);
        if session.started.is_none() {
            session.started = Some(Instant::now());
            session.ahead = true;
        }
        Ok(())
    }

    fn active(&mut self) -> bool {
        let started = lock(&self.0.session).started;
        started.is_some_and(|started| Instant::now() >= started + self.0.activation)
    }
}

impl InputNotes for FakeSession {
    fn activation_wait(&self) -> Option<Duration> {
        lock(&self.0.session).waited
    }
}

/// What `status` shows about a fake iPhone: what the physical iOS driver
/// reports of a phone whose runner, the one `agent-ios` builds, said hello,
/// its input going through `dtuhidd`, its frames from screenshots at the
/// device's rate, and its battery at 76%, charging on its cable.
#[cfg(feature = "ios")]
struct DeviceReport(Arc<Shared>);

#[cfg(feature = "ios")]
impl Report for DeviceReport {
    fn report(&self) -> TargetReport {
        let stalls = *lock(&self.0.stalls_met);
        let state = match self.0.lost() {
            Some(lost) => ios::RunnerState::Failed {
                code: "disconnected",
                message: lost.message,
            },
            None if stalls >= 2 => ios::RunnerState::Failed {
                code: "runner_died",
                message: "the runner stalled again after it was started again once".to_owned(),
            },
            None => ios::RunnerState::Ready,
        };
        let runner = ios::RunnerStatus {
            state,
            agent: Some(agent_ios::AGENT.to_owned()),
            capabilities: protocol::Capabilities::TREE
                | protocol::Capabilities::INPUT
                | protocol::Capabilities::SCREENSHOT
                | protocol::Capabilities::TEXT_SET,
            restarts: stalls.min(1),
            leftovers: self
                .0
                .runner
                .as_ref()
                .map(|runner| runner.leftovers.clone())
                .unwrap_or_default(),
            last_death: (stalls > 0).then(|| {
                "it stalled: 2 calls in a row were answered deadline_exceeded or busy, with no \
                 other answer between them"
                    .to_owned()
            }),
            ..ios::RunnerStatus::starting("the hello")
        };
        let status = ios::TargetStatus {
            runner: Some(runner),
            ..ios::TargetStatus::default()
        };
        let subscribed = self.0.captures.is_some_and(|captures| captures.subscribed);
        let facts = Facts {
            ios_version: Some(ios::VALIDATED_IOS.to_owned()),
            frames: self.0.delivered.load(Ordering::Relaxed),
            capture_rate: subscribed.then_some(f64::from(device::CAPTURES_A_SECOND)),
            frame_error: (!subscribed).then(|| "the fake iPhone's screenshots are off".to_owned()),
            battery: Some(ios::Battery {
                level: Some(76),
                charging: Some(true),
                external_power: Some(true),
            }),
            ..Facts::default()
        };
        device::status_report(&status, &facts)
    }
}

#[cfg(feature = "ios")]
fn device_report(subscribed: Option<bool>, shared: &Arc<Shared>) -> Option<Arc<dyn Report>> {
    subscribed.map(|_| Arc::new(DeviceReport(Arc::clone(shared))) as Arc<dyn Report>)
}

/// A daemon built without the iPhone driver has no fake iPhones to report.
#[cfg(not(feature = "ios"))]
fn device_report(_: Option<bool>, _: &Arc<Shared>) -> Option<Arc<dyn Report>> {
    None
}

/// A fake device of `platform`, attached: it shows its launcher. Its frames
/// come as `frames` says, and a fake whose frames are screenshots reports
/// itself as the physical iOS driver reports an iPhone; `timing` says when
/// its frames start, how late each change shows after the input or launch
/// that caused it, how long a launch splash lasts, when its input session
/// activates and how long detaching it takes. `lists` says how far a stroke
/// carries the list and whether one whose finger lifts moving glides it on;
/// `typing` says how its fields take
/// text whose method the target may choose. With `keyboard`, its keyboard
/// stays up over every screen of the fixture apps. From `driver` it takes a
/// fake iPhone's runner and the count each read of its tree adds to.
pub(crate) fn attach(
    platform: Platform,
    frames: Frames,
    timing: Timing,
    lists: Lists,
    typing: Typing,
    keyboard: bool,
    driver: FromDriver,
) -> Attachment {
    let subscribed = match frames {
        Frames::Screenshots { subscribed } => Some(subscribed),
        Frames::None | Frames::Stream => None,
    };
    let frames = frames.any();
    let Timing {
        latency,
        frame_delay,
        splash,
        activation,
        stop,
        slide,
        home_returns,
        read_cost,
        quiet,
    } = timing;
    let FromDriver {
        runner,
        reads,
        black,
    } = driver;
    let device = Device::new(platform)
        .with_keyboard(keyboard)
        .with_slide(slide)
        .with_home_returns(home_returns);
    let kit = device.kit;
    let pixels = |points: f64| (points * kit.scale()).round() as u32;
    let target = FakeTarget::new(read(&device.windows(), &device));
    // The Android agent and the Simulator's reader return every window
    // with each read, so a window that appears, such as SpringBoard's
    // prompt, arrives with the next read.
    target.whole_reads(true);
    target.black(black);
    target.frame_size(pixels(kit.width()), pixels(kit.height()), Rotation::R0);
    let shared = Arc::new(Shared {
        target: target.clone(),
        device: Mutex::new(device),
        visual: Mutex::new(Visual::default()),
        frames,
        latency,
        frames_from: (!frame_delay.is_zero()).then(|| target.clock().now() + frame_delay),
        splash,
        activation,
        session: Mutex::new(Session::default()),
        stop,
        read_cost,
        reads,
        lists,
        glide: Mutex::new(None),
        typing,
        keyboard_due: Mutex::new(None),
        lift_due: Mutex::new(None),
        home_due: Mutex::new(None),
        menu_due: Mutex::new(None),
        leave_due: Mutex::new(None),
        delivered: AtomicU64::new(0),
        captures: subscribed.map(|subscribed| Captures {
            from: target.clock().now(),
            every: CAPTURE_INTERVAL,
            subscribed,
        }),
        runner,
        stalls_met: Mutex::new(0),
        attached_at: Instant::now(),
    });
    shared.show(&lock(&shared.device), Change::Content);
    let part = || Part {
        shared: Arc::clone(&shared),
        target: target.clone(),
    };
    Attachment {
        backend: Backend {
            tree: Box::new(part()),
            events: Box::new(part()),
            frames: frames.then(|| Box::new(part()) as Box<dyn FrameSource>),
            input: Box::new(part()),
            clock: Box::new(part()),
        },
        apps: Box::new(part()),
        display: Box::new(FixedScreen(Size {
            width: kit.width(),
            height: kit.height(),
        })),
        // A fake iPhone's frames come as slowly as a physical one's.
        config: MirrorConfig {
            slow_frames: subscribed.map(|_| SlowFrames::every(CAPTURE_INTERVAL)),
            quiet_cap: (!quiet.is_zero()).then_some(quiet),
            ..MirrorConfig::default()
        },
        capture: None,
        report: device_report(subscribed, &shared),
        input_notes: (!activation.is_zero())
            .then(|| Arc::new(FakeSession(Arc::clone(&shared))) as Arc<dyn InputNotes>),
        input_session: (!activation.is_zero())
            .then(|| Box::new(FakeSession(Arc::clone(&shared))) as Box<dyn InputSession>),
        web: None,
        tools: None,
    }
}

/// What an attach takes from the driver that makes it.
#[derive(Default)]
pub(crate) struct FromDriver {
    /// For a fake iPhone, the runner the driver started for the attach.
    pub runner: Option<FakeRunner>,
    /// The driver's count of the reads of its targets' trees.
    pub reads: Arc<AtomicUsize>,
    /// Whether the target's frames are uniformly black.
    pub black: bool,
}

/// One of the backend's parts; all share the target and the device.
struct Part {
    shared: Arc<Shared>,
    target: FakeTarget,
}

impl TreeSource for Part {
    fn read(&mut self, request: &ReadRequest) -> Result<TreeRead, BackendError> {
        self.shared.reads.fetch_add(1, Ordering::Relaxed);
        if !self.shared.read_cost.is_zero() {
            std::thread::sleep(self.shared.read_cost);
        }
        self.shared.sync();
        if let Some(lost) = self.shared.lost().or_else(|| self.shared.stalled()) {
            return Err(lost);
        }
        self.target.read(request)
    }
}

impl EventStream for Part {
    fn next(&mut self, deadline: Instant) -> Option<Timed<StreamItem>> {
        loop {
            let now = self.shared.sync();
            if let Some(item) = self.target.next(now) {
                if self.shared.withheld(&item) {
                    continue;
                }
                if matches!(item.item, StreamItem::Frame(_)) {
                    self.shared.delivered.fetch_add(1, Ordering::Relaxed);
                }
                return Some(item);
            }
            if now >= deadline {
                return None;
            }
            std::thread::sleep((deadline - now).min(POLL));
        }
    }
}

impl FrameSource for Part {
    fn latest(&self) -> Option<FrameMeta> {
        self.shared.sync();
        let from = self.shared.frames_from;
        self.target
            .latest()
            .filter(|meta| from.is_none_or(|from| meta.at >= from))
    }

    fn latest_is_black(&self) -> bool {
        self.target.latest_is_black()
    }

    fn encode(&mut self, request: &EncodeRequest) -> Result<Vec<u8>, BackendError> {
        self.target.encode(request)
    }
}

impl InputSink for Part {
    fn perform(&mut self, input: &Input) -> Result<InputAck, BackendError> {
        // Input waits for the session to activate, as held input does.
        if let Some(wait) = self.shared.enter_session() {
            std::thread::sleep(wait);
        }
        // Keys take their time to type, as the Simulator driver types them.
        if let Input::Text { text, method, .. } = input {
            std::thread::sleep(typing_time(*method, text, self.shared.typing));
        }
        let now = self.shared.sync();
        if let Some(lost) = self.shared.lost() {
            return Err(lost);
        }
        // Text goes through the runner, the rest through dtuhidd.
        if matches!(input, Input::Text { .. })
            && let Some(stalled) = self.shared.stalled()
        {
            return Err(stalled);
        }
        let mut ack = self.target.perform(input)?;
        let mut device = lock(&self.shared.device);
        let before = device.screen();
        let changed = match input {
            Input::Tap { at, .. } => {
                // A tap on a list still gliding stops it where it is and
                // reaches nothing under it, as the platforms' scroll views
                // take a touch on content in motion.
                let gliding = lock(&self.shared.glide).is_some();
                if gliding && device.on_list((at.x, at.y)) {
                    *lock(&self.shared.glide) = None;
                    false
                } else {
                    let hit = tree::hit(&device.windows(), at.x, at.y);
                    device.tap(hit.as_deref(), (at.x, at.y))
                }
            }
            Input::Swipe {
                from,
                to,
                duration,
                release,
            } => {
                // A stroke catches a list still gliding.
                *lock(&self.shared.glide) = None;
                // The list scrolls up and down, so the finger's speed along
                // that axis is its release velocity; the glide follows the
                // stroke as it shows, after the latency.
                if self.shared.lists.fling && *release == Release::Moving {
                    let speed = (from.y - to.y).abs() / duration.as_secs_f64();
                    let platform = device.kit.platform;
                    let distance = app::glide(platform, speed) * (from.y - to.y).signum();
                    if distance != 0.0 {
                        *lock(&self.shared.glide) = Some(Glide {
                            at: (from.x, from.y),
                            from: now + self.shared.latency,
                            distance,
                            time: app::glide_time(platform, speed),
                            done: 0.0,
                            moved: None,
                        });
                    }
                }
                // A list that goes on past the finger, as iOS 27.0's did.
                let past = f64::from(self.shared.lists.carry) / 100.0 - 1.0;
                device.swipe((from.x, from.y), (to.x, to.y), past * (from.y - to.y).abs())
            }
            Input::Key { code, meta } => device.key(*code, *meta),
            Input::Text { text, node, method } => {
                let typing = self.shared.typing;
                let entry = entry(*method, text, typing);
                ack.method = Some(match entry {
                    Entry::Keys { .. } => TextMethod::KEYS,
                    Entry::Whole => TextMethod::DIRECT,
                });
                let field = node.map(|n| tree::identifier_of(&device.windows(), n.window, n.node));
                let typed = typing_time(*method, text, typing);
                // Under the late typing mode the field shows every key but
                // the last once they went in, and the last as long after
                // them as they took to type.
                let last = text.char_indices().last().filter(|_| !typed.is_zero());
                let (taken, changed) = match (field, last) {
                    (Some(None), _) => (None, false),
                    (field, Some((at, _))) => {
                        let id = field.flatten();
                        let shown = device.text(id.as_deref(), &text[..at], entry, typing);
                        if shown.is_some() {
                            let change = if device.screen() == before {
                                Change::Content
                            } else {
                                Change::Screen
                            };
                            self.shared.show(&device, change);
                            let rest = Entry::Keys { replace: false };
                            device.text(id.as_deref(), &text[at..], rest, typing);
                            let late = self.shared.latency + typed;
                            self.shared.show_after(&device, Change::Content, late);
                        }
                        (shown, false)
                    }
                    (Some(Some(id)), None) => {
                        let taken = device.text(Some(&id), text, entry, typing);
                        (taken, taken.unwrap_or(false))
                    }
                    (None, None) => {
                        let taken = device.text(None, text, entry, typing);
                        (taken, taken.unwrap_or(false))
                    }
                };
                ack.accepted = taken.is_some();
                changed
            }
        };
        if changed {
            let change = if device.screen() == before {
                Change::Content
            } else {
                Change::Screen
            };
            self.shared.show(&device, change);
        }
        self.shared.follow(&device, self.shared.latency);
        Ok(ack)
    }
}

impl Clock for Part {
    fn now(&self) -> Instant {
        self.shared.sync()
    }
}

impl AppControl for Part {
    fn launch(&mut self, app: &str, launch: &Launch, _: Instant) -> Result<Launched, DriverError> {
        self.shared.sync();
        let mut device = lock(&self.shared.device);
        let starts = launch.relaunch || !device.runs(app);
        if launch.relaunch && device.runs(app) {
            // The stopped process leaves the screen at once; the new one
            // shows its own after the latency, as a relaunched app does.
            device.terminate(app)?;
            self.shared
                .show_after(&device, Change::Screen, Duration::ZERO);
        }
        device.launch(app, launch)?;
        let splash = self.shared.splash;
        if starts && !splash.is_zero() && device.is_fixture(app) {
            // A process that starts shows its launch splash first.
            let latency = self.shared.latency;
            self.shared.show_windows(
                &device.splash_windows(app),
                &device,
                Change::Screen,
                latency,
            );
            self.shared
                .show_after(&device, Change::Screen, latency + splash);
        } else {
            self.shared.show(&device, Change::Screen);
        }
        self.shared.follow(&device, self.shared.latency);
        Ok(Launched::default())
    }

    fn open_url(&mut self, url: &str, app: Option<&str>, _: Instant) -> Result<(), DriverError> {
        self.shared.sync();
        let mut device = lock(&self.shared.device);
        if device.open_url(url, app)? {
            self.shared.show(&device, Change::Screen);
            self.shared.follow(&device, self.shared.latency);
        }
        Ok(())
    }

    fn terminate(&mut self, app: &str) -> Result<(), DriverError> {
        self.shared.sync();
        let mut device = lock(&self.shared.device);
        let before = device.screen();
        device.terminate(app)?;
        let change = if device.screen() == before {
            Change::Content
        } else {
            Change::Screen
        };
        self.shared.show(&device, change);
        self.shared.follow(&device, self.shared.latency);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Task 10.23: text whose method the target may choose is typed key by
    /// key in a field's place under a typing mode that types keys, up to the
    /// Simulator's 32 characters, and goes in whole otherwise; direct text
    /// always goes in whole and keys always add to the field.
    #[test]
    fn text_is_typed_as_the_simulator_types_it_only_under_a_typing_mode_that_types_keys() {
        let long = "abcdefghijklmnopqrstuvwxyz0123456789";
        let fill = Entry::Keys { replace: true };
        for typing in [Typing::Keys, Typing::Reorder] {
            assert_eq!(entry(TextMethod::AUTO, "nobel", typing), fill);
            assert_eq!(entry(TextMethod::AUTO, &long[..32], typing), fill);
            assert_eq!(entry(TextMethod::AUTO, long, typing), Entry::Whole);
        }
        for typing in [Typing::Whole, Typing::Max(4)] {
            assert_eq!(entry(TextMethod::AUTO, "nobel", typing), Entry::Whole);
        }
        for typing in [Typing::Whole, Typing::Keys, Typing::Reorder] {
            assert_eq!(entry(TextMethod::DIRECT, "nobel", typing), Entry::Whole);
            assert_eq!(
                entry(TextMethod::KEYS, "nobel", typing),
                Entry::Keys { replace: false }
            );
        }
    }

    /// The frames an attachment's event stream delivers within `window`.
    fn frames_within(attachment: &mut Attachment, window: Duration) -> Vec<FrameMeta> {
        let deadline = Instant::now() + window;
        let mut frames = Vec::new();
        while let Some(item) = attachment.backend.events.next(deadline) {
            if let StreamItem::Frame(meta) = item.item {
                frames.push(meta);
            }
        }
        frames
    }

    /// Task 8.15: a fixture app whose process starts shows its launch
    /// splash, one image, for the splash's length before its first screen.
    /// The fake shows the splash from its clock's time at the launch, with
    /// no latency, and the first screen the splash's length after; that
    /// time falls between the instant taken before the launch and the one
    /// taken once it returned, so the clock witnesses what each read shows
    /// however late the host runs the test's steps: a read that finished
    /// before the splash's earliest end shows the splash and no login, and
    /// a read that started after its latest end shows the login and no
    /// splash. The first read, 50 ms in, is claimed only when it finished
    /// in time, which a host that oversleeps the 50 ms or stalls the test
    /// past the splash does not vouch for; the second waits past the latest
    /// end, so its claim always holds.
    #[test]
    fn a_launch_shows_the_splash_before_the_first_screen() {
        let timing = Timing {
            splash: Duration::from_millis(150),
            ..Timing::default()
        };
        let mut attachment = attach(
            Platform::Ios,
            Frames::None,
            timing,
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        let read = |attachment: &mut Attachment| {
            let request = ReadRequest {
                windows: None,
                reason: mirror::backend::ReadReason::Attach,
            };
            format!("{:?}", attachment.backend.tree.read(&request).unwrap())
        };
        let launched = Instant::now();
        attachment
            .apps
            .launch(
                super::super::app::FIXTURE,
                &Launch::default(),
                Instant::now(),
            )
            .unwrap();
        let returned = Instant::now();
        std::thread::sleep(Duration::from_millis(50));
        let splash = read(&mut attachment);
        if Instant::now() < launched + timing.splash {
            assert!(splash.contains("SplashScreenLegacy"), "{splash}");
            assert!(!splash.contains("login-submit"), "{splash}");
        }
        let ended = returned + timing.splash;
        std::thread::sleep(ended.saturating_duration_since(Instant::now()));
        let screen = read(&mut attachment);
        assert!(screen.contains("login-submit"), "{screen}");
        assert!(!screen.contains("SplashScreenLegacy"), "{screen}");
    }

    /// Task 8.15: input waits for the input session to activate, which
    /// starts with the first input or ahead of it.
    #[test]
    fn input_waits_for_the_session_to_activate_unless_it_started_ahead() {
        let timing = Timing {
            activation: Duration::from_millis(150),
            ..Timing::default()
        };
        let tap = Input::Tap {
            at: mirror::Point::new(1.0, 1.0),
            hold: None,
        };
        let mut cold = attach(
            Platform::Ios,
            Frames::None,
            timing,
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        let started = Instant::now();
        cold.backend.input.perform(&tap).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(150));
        assert!(cold.input_notes.unwrap().activation_wait().is_some());

        let mut warm = attach(
            Platform::Ios,
            Frames::None,
            timing,
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        let session = warm.input_session.as_mut().unwrap();
        session.start().unwrap();
        assert!(!session.active());
        std::thread::sleep(Duration::from_millis(150));
        assert!(session.active());
        let started = Instant::now();
        warm.backend.input.perform(&tap).unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(
            warm.input_notes.unwrap().activation_wait(),
            Some(Duration::ZERO),
            "the first input of the session, which waited no time"
        );
    }

    /// Physical-ios, task 5.2 (design D23): a fake iPhone's frames are
    /// screenshots polled at the device's rate, about 19 a second, so the
    /// Anim tab's spinner, which a Simulator's stream shows 60 times a
    /// second, shows in at most one frame a capture interval; its
    /// attachment sets the mirror for slow frames, and its windows send no
    /// change events. A frame shows the latest capture when the fake is
    /// next called and is stamped then, so the frames are counted in
    /// captures, which hold whatever the host's load: each frame shows a
    /// capture after the frame before it and is stamped before the capture
    /// after its own, so n frames span more than n - 2 capture intervals,
    /// and no more frames come than captures since the attach. The stream
    /// is not held to captures.
    #[test]
    fn a_fake_iphones_frames_come_at_the_devices_rate() {
        let anim = Launch {
            relaunch: false,
            env: vec![("FIXTURE_INITIAL_TAB".into(), "anim".into())],
        };
        let polled = Frames::Screenshots { subscribed: true };
        let attached = Instant::now();
        let mut phone = attach(
            Platform::Ios,
            polled,
            Timing::default(),
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        assert_eq!(
            phone.config.slow_frames,
            Some(SlowFrames::every(CAPTURE_INTERVAL))
        );
        phone
            .apps
            .launch(app::FIXTURE, &anim, Instant::now())
            .unwrap();
        let frames = frames_within(&mut phone, Duration::from_millis(600));
        let elapsed = attached.elapsed();
        let captures = elapsed.as_nanos() / CAPTURE_INTERVAL.as_nanos() + 1;
        assert!(
            frames.len() >= 2 && frames.len() as u128 <= captures,
            "{} frames in the {captures} captures of {elapsed:?}: {frames:?}",
            frames.len()
        );
        let span = frames[frames.len() - 1].at - frames[0].at;
        let intervals = u32::try_from(frames.len() - 2).expect("a few frames");
        assert!(
            span > CAPTURE_INTERVAL * intervals,
            "{} frames over {span:?}: {frames:?}",
            frames.len()
        );
        let request = ReadRequest {
            windows: None,
            reason: mirror::backend::ReadReason::Attach,
        };
        let read = phone.backend.tree.read(&request).unwrap();
        assert!(
            read.snapshot
                .windows
                .iter()
                .all(|window| window.emits_events == Some(false)),
            "{:?}",
            read.snapshot.windows
        );

        let mut simulator = attach(
            Platform::Ios,
            Frames::Stream,
            Timing::default(),
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        assert_eq!(simulator.config.slow_frames, None);
        simulator
            .apps
            .launch(app::FIXTURE, &anim, Instant::now())
            .unwrap();
        let streamed = frames_within(&mut simulator, Duration::from_millis(600));
        assert!(
            streamed
                .windows(2)
                .any(|pair| pair[1].at - pair[0].at < CAPTURE_INTERVAL),
            "{} frames: {streamed:?}",
            streamed.len()
        );
    }

    /// Profiling, task 2.1: the display shows the Anim tab's spinner
    /// turning until the change that stops it shows, as a device's display
    /// shows the screen before an input until the input's effect comes: on
    /// a fake Simulator whose changes show 120 ms after their cause, the
    /// frames go on changing after a tap on the Animate toggle until its
    /// change shows, and hold still after its frame.
    #[test]
    fn the_spinner_turns_until_the_change_that_stops_it_shows() {
        let latency = Duration::from_millis(120);
        let mut attachment = attach(
            Platform::Ios,
            Frames::Stream,
            Timing {
                latency,
                ..Timing::default()
            },
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        let anim = Launch {
            relaunch: false,
            env: vec![("FIXTURE_INITIAL_TAB".into(), "anim".into())],
        };
        attachment
            .apps
            .launch(app::FIXTURE, &anim, Instant::now())
            .unwrap();
        let mut mirror = mirror::Mirror::new(attachment.backend, attachment.config);
        mirror
            .run_until(Instant::now() + latency + Duration::from_millis(200))
            .unwrap();
        let listing = mirror
            .snapshot(&mirror::SnapshotOptions::interactive())
            .unwrap();
        let toggle = listing
            .by_identifier("anim-toggle")
            .and_then(|element| element.reference)
            .unwrap_or_else(|| panic!("the Animate toggle:\n{}", listing.text));
        mirror
            .act(&mirror::Action::Tap {
                target: mirror::Target::Ref(toggle),
                hold: None,
            })
            .unwrap();
        let tapped = Instant::now();
        mirror.run_until(tapped + latency * 3).unwrap();
        let changes = mirror.frame_changes_since(tapped);
        let before = changes.iter().filter(|&&at| at < tapped + latency).count();
        assert!(
            before >= 3,
            "the spinner turns until the change shows: {changes:?}"
        );
        let shown = tapped + latency + Duration::from_millis(20);
        let after: Vec<_> = changes.iter().filter(|&&at| at > shown).collect();
        assert!(after.is_empty(), "still once it showed: {changes:?}");
    }

    /// Task 8.13: a frame stream that starts after the attach, as an
    /// emulator's does once its subscription is up, delivers nothing before
    /// it starts and then the screen shown when it starts.
    #[test]
    fn a_late_frame_stream_delivers_nothing_before_it_starts_then_the_screen_shown() {
        let attached = Instant::now();
        let mut late = attach(
            Platform::Android,
            Frames::Stream,
            Timing {
                frame_delay: Duration::from_millis(150),
                ..Timing::default()
            },
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        assert!(frames_within(&mut late, Duration::from_millis(100)).is_empty());
        assert!(late.backend.frames.as_ref().unwrap().latest().is_none());
        let first = frames_within(&mut late, Duration::from_millis(150));
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(first[0].at >= attached + Duration::from_millis(150));
        assert_eq!(
            late.backend.frames.as_ref().unwrap().latest(),
            Some(first[0])
        );

        // The same device without a delay shows its launcher's frame at once.
        let mut prompt = attach(
            Platform::Android,
            Frames::Stream,
            Timing::default(),
            Lists::default(),
            Typing::Whole,
            false,
            FromDriver::default(),
        );
        let at_once = frames_within(&mut prompt, Duration::from_millis(50));
        assert_eq!(at_once.len(), 1, "{at_once:?}");
        assert_eq!(at_once[0].hash, first[0].hash, "the same launcher");
    }
}
