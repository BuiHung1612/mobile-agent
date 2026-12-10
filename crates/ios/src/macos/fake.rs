//! A fake device behind a fake tunnel, for the tests: an RSD endpoint that
//! answers the handshake with the services spike S9 recorded on the iPhone SE
//! (3rd generation) with iOS 26.6.2, each on a port of its own, and service
//! ports that accept connections, served by handlers the tests register.
//! The tunnel can drop, as jktcp's does when its adapter dies, and the
//! device can go away and come back.
//!
//! Its DVT speaks DTX through `idevice`'s own message types: it opens
//! channels, launches the apps installed on it, signals and lists
//! processes, records every call with its arguments decoded, and refuses a
//! launch with an archived `NSError` as the phone does. A primitive pid in a
//! signal drops the connection, as `kill_app`'s did on iOS 26.6.2 (S9). Its
//! usbmuxd side, [`FakeLink`], reads the lock and installs bundles. It can
//! show the SwiftUI fixture (`fake_fixture.rs`), which its DVT launches, its
//! `dtuhidd` taps and its runner reads.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use idevice::dvt::message::{Aux, AuxValue, Message, MessageHeader, PayloadHeader};

use super::capture::{SCREENSHOT, TAKE_SCREENSHOT};
use super::dvt::{
    DEVICE_INFO, IS_RUNNING_PID, LAUNCH, PROCESS_CONTROL, RUNNING_PROCESSES, SEND_SIGNAL,
};
use super::fake_fixture::{self, FakeFixture};
use idevice::provider::RsdProvider;
use idevice::xpc::{XPCMessage, XPCObject};
use idevice::{IdeviceError, ReadWrite};
use plist::{Dictionary, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

use super::fake_xpc::{
    HidEvent, TimedHid, XpcService, keyboard_surface, recorded_surfaces, serve_xpc,
};
use super::host::Link;
use super::image::Mounter;
use super::tunnel::Opener;
use crate::discovery::tests::recorded_images;
use crate::model::{Capture, RUNNER_BUNDLE_ID, RUNNER_PORT};
use crate::runner::TunnelEnds;
use crate::services;

/// CoreDevice's display service, asked whether it lists media features.
const DISPLAY: &str = "com.apple.coredevice.displayservice";

/// The fake runner's executable, as S10's runner names it.
pub(crate) const RUNNER_EXECUTABLE: &str = "MobipilotRunner-Runner";

/// The port the fake RSD answers on.
const RSD_PORT: u16 = 58783;
/// The first service port.
const FIRST_PORT: u16 = 50000;

/// Serves one connection to a service port.
pub(crate) type Handler =
    Arc<dyn Fn(DuplexStream) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Default)]
struct State {
    /// The tunnel generation that serves; a provider of an older one fails
    /// as jktcp's does once its adapter is gone.
    generation: u32,
    gone: bool,
    /// usbmuxd's number for the device after its first plug: 1, then one
    /// more at every replug, as usbmuxd numbers a device anew.
    replugs: u32,
    rsd_silent: bool,
    opens: u32,
    closed: u32,
    connections: Vec<u16>,
}

/// A process of the fake device.
#[derive(Clone, Debug)]
struct FakeProcess {
    pid: u32,
    name: String,
    bundle_id: Option<String>,
    path: String,
}

/// What the fake DVT knows and was asked.
struct Dvt {
    /// The installed apps by bundle identifier, with their executables.
    apps: HashMap<String, String>,
    processes: Vec<FakeProcess>,
    next_pid: u32,
    calls: Vec<DvtCall>,
    refuse_launches: bool,
    silent: bool,
    closed: bool,
    /// What a launched app prints, which process control sends on its
    /// channel before the launch's reply, as the phone sent the Expo
    /// fixture's output.
    launch_output: Vec<String>,
}

impl Default for Dvt {
    fn default() -> Dvt {
        Dvt {
            apps: HashMap::new(),
            processes: vec![
                FakeProcess {
                    pid: 1,
                    name: "launchd".into(),
                    bundle_id: None,
                    path: "/sbin/launchd".into(),
                },
                FakeProcess {
                    pid: 34,
                    name: "SpringBoard".into(),
                    bundle_id: Some("com.apple.springboard".into()),
                    path: "/System/Library/CoreServices/SpringBoard.app/SpringBoard".into(),
                },
            ],
            next_pid: 1000,
            calls: Vec::new(),
            refuse_launches: false,
            silent: false,
            closed: false,
            launch_output: Vec::new(),
        }
    }
}

/// What the fake usbmuxd side knows and was asked.
#[derive(Default)]
struct LinkState {
    locked: bool,
    lock_reads: u32,
    install_failure: Option<String>,
    installs: Vec<PathBuf>,
}

/// The fake device's screen: the PNG captured, how long a capture takes,
/// the captures each service took, and the display service's features;
/// for each service, DVT's then CoreDevice's, the connections that serve
/// it, numbered as they open, and those that answer no capture.
#[derive(Default)]
struct Screen {
    png: Vec<u8>,
    delay: Duration,
    captures: [u64; 2],
    /// When each capture was served, by service.
    served: [Vec<Instant>; 2],
    features: u64,
    /// The number the next connection to each service takes.
    next_connection: [u64; 2],
    /// Connections numbered below this answer no capture.
    stalled_below: [u64; 2],
    /// Whether every connection answers no capture, new ones too.
    stalled: [bool; 2],
    /// Whether the next capture closes its connection instead.
    dropping: [bool; 2],
    /// How many CoreDevice captures answer error 25003, a capture already
    /// in progress, before one is served.
    busy: u32,
}

/// The runner on the fake device: the version installed, which its hello
/// names, and the process serving its port.
#[derive(Default)]
pub(crate) struct RunnerState {
    pub(crate) installed: Option<String>,
    pub(crate) running: Option<RunningRunner>,
    /// Connections to the runner's port so far.
    pub(crate) connections: u32,
    /// The requests the runner served, by method name.
    pub(crate) served: Vec<String>,
    /// Whether the runner process serving has fallen silent: it keeps its
    /// connection and answers nothing on it.
    pub(crate) silent: bool,
    /// Whether the runner process serving is stuck: its worker keeps the
    /// next request it takes, which its session answers `deadline_exceeded`
    /// at the request's deadline, and every later request is answered
    /// `busy`, its pings still answered.
    pub(crate) stuck: bool,
    /// Whether the runner process serving answers pings and nothing else:
    /// no request, not even its session's answer to a passed deadline.
    pub(crate) muted: bool,
}

/// A runner process of the fake device.
#[derive(Clone, Debug)]
pub(crate) struct RunningRunner {
    pub(crate) pid: u32,
    pub(crate) version: String,
    /// Left from a lost session: it says hello and closes the connection,
    /// as S10's runner did after a cable pull.
    pub(crate) stale: bool,
    /// The address it listens on instead of the loopback, when it was
    /// launched with the host's `MOBIPILOT_RUNNER_BIND`.
    pub(crate) bound: Option<IpAddr>,
}

/// One argument of a DTX call, as the fake DVT decoded it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Arg {
    /// An archived object, unarchived.
    Archived(Value),
    /// A primitive integer, as `kill_app` sends a pid.
    Primitive(i64),
    Text(String),
    Other,
}

/// One call the fake DVT took.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DvtCall {
    /// The channel's identifier, such as DVT's process control.
    pub service: String,
    pub selector: String,
    pub args: Vec<Arg>,
}

/// The device behind the fake tunnel.
pub(crate) struct FakeDevice {
    /// Each service's name, port and recorded entry, in the recording's
    /// order.
    services: Vec<(String, u16, Dictionary)>,
    properties: Dictionary,
    state: Mutex<State>,
    /// The serving generation, for the connections open over a tunnel,
    /// which close when it drops.
    generations: tokio::sync::watch::Sender<u32>,
    handlers: Mutex<HashMap<u16, Handler>>,
    dvt: Mutex<Dvt>,
    link: Mutex<LinkState>,
    runner: Mutex<RunnerState>,
    /// The addresses its tunnels have.
    ends: Mutex<TunnelEnds>,
    /// Bumped when the runner process ends, which closes its connections
    /// and ends the test manager's session that started it.
    pub(crate) runner_deaths: tokio::sync::watch::Sender<u64>,
    /// Bumped when the cable is pulled, which closes every connection
    /// through usbmuxd: the runner's socket and the test manager's session.
    /// The runner's process outlives it, as it did in S10.
    pub(crate) pulls: tokio::sync::watch::Sender<u64>,
    /// What `dtuhidd` took, in order.
    hid: Mutex<Vec<TimedHid>>,
    /// The screen both screenshot services capture.
    screen: Mutex<Screen>,
    /// The virtual keyboards registered, with what they were created with.
    keyboards: Mutex<Vec<(u64, Dictionary)>>,
    /// The SwiftUI fixture the runner reads, when the device shows it;
    /// without it the runner reads an empty tree.
    fixture: Mutex<Option<FakeFixture>>,
}

impl fmt::Debug for FakeDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeDevice")
            .field("services", &self.services.len())
            .finish_non_exhaustive()
    }
}

impl FakeDevice {
    /// The device as spike S9 recorded its handshake: 82 services.
    pub(crate) fn recorded() -> Arc<FakeDevice> {
        FakeDevice::without(&[])
    }

    /// The recorded device without the services named.
    pub(crate) fn without(names: &[&str]) -> Arc<FakeDevice> {
        let recording: Dictionary =
            plist::from_bytes(include_bytes!("../../tests/fixtures/rsd-handshake.plist"))
                .expect("the recorded handshake parses");
        let entries = recording
            .get("Services")
            .and_then(Value::as_array)
            .expect("the recorded services");
        let mut services = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let entry = entry.as_dictionary().expect("a service entry").clone();
            let name = entry
                .get("Name")
                .and_then(Value::as_string)
                .expect("a name")
                .to_owned();
            if names.contains(&name.as_str()) {
                continue;
            }
            let port = FIRST_PORT + u16::try_from(index).expect("few services");
            services.push((name, port, entry));
        }
        Arc::new(FakeDevice {
            services,
            properties: recording
                .get("Properties")
                .and_then(Value::as_dictionary)
                .cloned()
                .unwrap_or_default(),
            state: Mutex::new(State::default()),
            generations: tokio::sync::watch::Sender::new(0),
            handlers: Mutex::new(HashMap::new()),
            dvt: Mutex::new(Dvt::default()),
            link: Mutex::new(LinkState::default()),
            runner: Mutex::new(RunnerState::default()),
            ends: Mutex::new(TUNNEL_ENDS),
            runner_deaths: tokio::sync::watch::Sender::new(0),
            pulls: tokio::sync::watch::Sender::new(0),
            hid: Mutex::new(Vec::new()),
            keyboards: Mutex::new(Vec::new()),
            screen: Mutex::new(Screen::default()),
            fixture: Mutex::new(None),
        })
    }

    /// Installs the SwiftUI fixture and shows it: DVT's launches start it,
    /// `dtuhidd`'s touches tap it, and the runner reads it and enters text
    /// into it.
    pub(crate) fn show_fixture(&self, fixture: FakeFixture) {
        self.install_app(fake_fixture::SWIFTUI, fake_fixture::EXECUTABLE);
        *self.fixture() = Some(fixture);
    }

    /// The SwiftUI fixture, when the device shows it.
    pub(crate) fn fixture(&self) -> MutexGuard<'_, Option<FakeFixture>> {
        self.fixture
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn screen(&self) -> MutexGuard<'_, Screen> {
        self.screen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Shows `png` on the screen: what the next captures return.
    pub(crate) fn show(&self, png: Vec<u8>) {
        self.screen().png = png;
    }

    /// Makes every capture take `delay`, as the phone's took 42 to 130 ms.
    pub(crate) fn capture_delay(&self, delay: Duration) {
        self.screen().delay = delay;
    }

    /// Makes the display service list `features` (0 on iOS 26.6.2).
    pub(crate) fn media_features(&self, features: u64) {
        self.screen().features = features;
    }

    /// The number a new connection to the capture service `service` takes.
    pub(crate) fn capture_connection(&self, service: usize) -> u64 {
        let mut screen = self.screen();
        screen.next_connection[service] += 1;
        screen.next_connection[service] - 1
    }

    /// A capture of the screen on `service`, through its connection
    /// `connection`, after the capture delay; `None` closes the connection
    /// instead, and a stalled connection never answers.
    pub(crate) async fn capture(&self, service: usize, connection: u64) -> Option<Vec<u8>> {
        let (delay, stalled, dropping) = {
            let mut screen = self.screen();
            let stalled = screen.stalled[service] || connection < screen.stalled_below[service];
            (
                screen.delay,
                stalled,
                std::mem::take(&mut screen.dropping[service]),
            )
        };
        if dropping {
            return None;
        }
        if stalled {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(delay).await;
        let mut screen = self.screen();
        screen.captures[service] += 1;
        screen.served[service].push(Instant::now());
        Some(screen.png.clone())
    }

    /// Captures taken so far: DVT's, then CoreDevice's.
    pub(crate) fn captures(&self) -> [u64; 2] {
        self.screen().captures
    }

    /// When each capture on `connection`'s service was served.
    pub(crate) fn served(&self, connection: Capture) -> Vec<Instant> {
        self.screen().served[connection.index()].clone()
    }

    /// Makes `connection`'s service answer no capture on the connections
    /// open now; a connection opened after answers again.
    pub(crate) fn stall_capture_connections(&self, connection: Capture) {
        let mut screen = self.screen();
        let service = connection.index();
        screen.stalled_below[service] = screen.next_connection[service];
    }

    /// Makes `connection`'s service answer no capture on any connection,
    /// new ones too, as DVT's `takeScreenshot` answered none in task 9.6
    /// (`probes/dvt-screenshot-fixed.txt`).
    pub(crate) fn stall_captures(&self, connection: Capture) {
        self.screen().stalled[connection.index()] = true;
    }

    /// Makes the next capture on `connection`'s service close its
    /// connection instead of answering, as a dropped connection does.
    pub(crate) fn drop_capture_connection(&self, connection: Capture) {
        self.screen().dropping[connection.index()] = true;
    }

    /// Makes the next `times` CoreDevice captures answer that a capture is
    /// already in progress.
    pub(crate) fn busy_captures(&self, times: u32) {
        self.screen().busy = times;
    }

    /// Whether this CoreDevice capture is refused as busy.
    pub(crate) fn take_busy(&self) -> bool {
        let mut screen = self.screen();
        let busy = screen.busy > 0;
        screen.busy = screen.busy.saturating_sub(1);
        busy
    }

    pub(crate) fn features(&self) -> u64 {
        self.screen().features
    }

    /// Records what `dtuhidd` took; a touch reaches the fixture shown.
    pub(crate) fn record_hid(&self, event: HidEvent) {
        let touch = match event {
            HidEvent::Touch { state, x, y } => Some((state, x, y)),
            _ => None,
        };
        self.hid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(TimedHid {
                at: std::time::Instant::now(),
                event,
            });
        if let (Some((state, x, y)), Some(fixture)) = (touch, self.fixture().as_mut()) {
            fixture.touch(state, x, y);
        }
    }

    /// What `dtuhidd` took, in order, with when.
    pub(crate) fn hid_events(&self) -> Vec<TimedHid> {
        self.hid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn keyboards(&self) -> MutexGuard<'_, Vec<(u64, Dictionary)>> {
        self.keyboards
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The virtual keyboard `id`, when it is registered.
    pub(crate) fn keyboard(&self, id: u64) -> Option<Dictionary> {
        self.keyboards()
            .iter()
            .find(|(registered, _)| *registered == id)
            .map(|(_, created)| created.clone())
    }

    pub(crate) fn register_keyboard(&self, id: u64, created: Dictionary) {
        self.keyboards().push((id, created));
        self.record_hid(HidEvent::KeyboardCreated(id));
    }

    pub(crate) fn remove_keyboard(&self, id: u64) {
        self.keyboards().retain(|(registered, _)| *registered != id);
        self.record_hid(HidEvent::KeyboardRemoved(id));
    }

    /// The surfaces the universal HID service lists: the phone's and the
    /// keyboards registered.
    pub(crate) fn hid_surfaces(&self) -> Vec<Value> {
        let mut surfaces = recorded_surfaces();
        surfaces.extend(
            self.keyboards()
                .iter()
                .map(|(id, created)| keyboard_surface(*id, created)),
        );
        surfaces
    }

    /// Gives the device's tunnels `ends` from now on.
    pub(crate) fn set_tunnel_ends(&self, ends: TunnelEnds) {
        *self
            .ends
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ends;
    }

    fn tunnel_ends(&self) -> TunnelEnds {
        *self
            .ends
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn runner_state(&self) -> MutexGuard<'_, RunnerState> {
        self.runner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Installs the runner of `version`, as the installation proxy would.
    pub(crate) fn install_runner(&self, version: &str) {
        self.install_app(RUNNER_BUNDLE_ID, RUNNER_EXECUTABLE);
        self.runner_state().installed = Some(version.to_owned());
    }

    /// Starts the installed runner's process, as the test manager does, and
    /// returns its pid; `None` when no runner is installed.
    pub(crate) fn launch_runner(&self, bound: Option<IpAddr>) -> Option<u32> {
        let version = self.runner_state().installed.clone()?;
        let pid = self.spawn_runner(&version, false);
        if let Some(running) = self.runner_state().running.as_mut() {
            running.bound = bound;
        }
        Some(pid)
    }

    /// Leaves a runner process of `version` running, as a lost session
    /// does, and returns its pid.
    pub(crate) fn leave_runner(&self, version: &str) -> u32 {
        self.spawn_runner(version, true)
    }

    fn spawn_runner(&self, version: &str, stale: bool) -> u32 {
        let mut dvt = self.dvt();
        let pid = dvt.next_pid;
        dvt.next_pid += 1;
        dvt.processes.push(FakeProcess {
            pid,
            name: RUNNER_EXECUTABLE.into(),
            bundle_id: Some(RUNNER_BUNDLE_ID.into()),
            path: format!(
                "/var/containers/Bundle/Application/PLACEHOLDER/{RUNNER_EXECUTABLE}.app/{RUNNER_EXECUTABLE}"
            ),
        });
        drop(dvt);
        let mut runner = self.runner_state();
        runner.running = Some(RunningRunner {
            pid,
            version: version.to_owned(),
            stale,
            bound: None,
        });
        runner.silent = false;
        runner.stuck = false;
        runner.muted = false;
        pid
    }

    /// The runner process serving, if any.
    pub(crate) fn runner(&self) -> Option<RunningRunner> {
        self.runner_state().running.clone()
    }

    /// Ends the runner process, as a crash or SIGKILL does: its connections
    /// close and the test manager's session ends.
    pub(crate) fn kill_runner(&self) {
        let pid = self.runner_state().running.take().map(|runner| runner.pid);
        if let Some(pid) = pid {
            self.dvt().processes.retain(|process| process.pid != pid);
        }
        self.runner_deaths.send_modify(|deaths| *deaths += 1);
    }

    /// Makes the runner process fall silent: it keeps its connection open
    /// and answers nothing on it, pings included, while its process stays,
    /// as the phone's runner did in the measured run (task 9.3), so the
    /// host's session declares the connection gone after three silent pings.
    pub(crate) fn silence_runner(&self) {
        self.runner_state().silent = true;
    }

    /// Makes the runner process serving get stuck on the next request it
    /// takes, as the phone's runner did on the 43rd emptying fill of every
    /// session in task 9.6 (`probes/text-hang-swiftui-*.jsonl`): its worker
    /// keeps that request, which its session answers `deadline_exceeded` at
    /// the request's deadline, and answers every later one `busy`, while
    /// its connection stays alive, pings answered, until its process ends.
    pub(crate) fn stall_runner(&self) {
        self.runner_state().stuck = true;
    }

    /// Makes the runner process serving answer pings and nothing else, its
    /// connection alive: no request is answered, not even by its session at
    /// the request's deadline.
    pub(crate) fn mute_runner(&self) {
        self.runner_state().muted = true;
    }

    /// The requests the runner served, by method name.
    pub(crate) fn runner_served(&self) -> Vec<String> {
        self.runner_state().served.clone()
    }

    fn dvt(&self) -> MutexGuard<'_, Dvt> {
        self.dvt
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn link(&self) -> MutexGuard<'_, LinkState> {
        self.link
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Installs an app, as the installation proxy would.
    pub(crate) fn install_app(&self, bundle_id: &str, executable: &str) {
        self.dvt()
            .apps
            .insert(bundle_id.to_owned(), executable.to_owned());
    }

    /// Whether the app `bundle_id` is installed.
    pub(crate) fn is_installed(&self, bundle_id: &str) -> bool {
        self.dvt().apps.contains_key(bundle_id)
    }

    /// The pids of `bundle_id`'s processes.
    pub(crate) fn running(&self, bundle_id: &str) -> Vec<u32> {
        self.dvt()
            .processes
            .iter()
            .filter(|process| process.bundle_id.as_deref() == Some(bundle_id))
            .map(|process| process.pid)
            .collect()
    }

    /// Every call DVT took, in order.
    pub(crate) fn dvt_calls(&self) -> Vec<DvtCall> {
        self.dvt().calls.clone()
    }

    /// Makes DVT refuse every launch.
    pub(crate) fn refuse_launches(&self) {
        self.dvt().refuse_launches = true;
    }

    /// Makes every launched app print `lines`, which process control sends
    /// as `outputReceived:fromProcess:atTime:` before the launch's reply.
    pub(crate) fn print_on_launch(&self, lines: &[&str]) {
        self.dvt().launch_output = lines.iter().map(|line| (*line).to_owned()).collect();
    }

    /// What a launched app prints.
    fn launch_output(&self) -> Vec<String> {
        self.dvt().launch_output.clone()
    }

    /// Makes DVT take calls and answer none.
    pub(crate) fn silence_dvt(&self) {
        self.dvt().silent = true;
    }

    /// Makes DVT close every connection at its next call.
    pub(crate) fn close_dvt(&self) {
        self.dvt().closed = true;
    }

    /// Locks or unlocks the device.
    pub(crate) fn set_locked(&self, locked: bool) {
        self.link().locked = locked;
    }

    /// How many times the lock was read.
    pub(crate) fn lock_reads(&self) -> u32 {
        self.link().lock_reads
    }

    /// Makes the installation proxy refuse every bundle with `reason`.
    pub(crate) fn fail_installs(&self, reason: &str) {
        self.link().install_failure = Some(reason.to_owned());
    }

    /// The bundles installed so far, by their paths on the host.
    pub(crate) fn installs(&self) -> Vec<PathBuf> {
        self.link().installs.clone()
    }

    /// What DVT answers `selector` on the channel `service` with, or `None`
    /// for no reply; an error closes the connection.
    fn answer(&self, service: &str, selector: &str, args: Vec<Arg>) -> Result<Option<Reply>, ()> {
        let mut dvt = self.dvt();
        dvt.calls.push(DvtCall {
            service: service.to_owned(),
            selector: selector.to_owned(),
            args: args.clone(),
        });
        if dvt.closed {
            return Err(());
        }
        if dvt.silent {
            return Ok(None);
        }
        let reply = match (service, selector) {
            (PROCESS_CONTROL, LAUNCH) => {
                let bundle = match args.get(1) {
                    Some(Arg::Archived(Value::String(bundle))) => bundle.clone(),
                    _ => String::new(),
                };
                let kill_existing = matches!(
                    args.get(4),
                    Some(Arg::Archived(Value::Dictionary(options)))
                        if options.get("KillExisting").and_then(Value::as_boolean) == Some(true)
                );
                let executable = dvt.apps.get(&bundle).cloned();
                match executable {
                    Some(executable) if !dvt.refuse_launches => {
                        let running = dvt
                            .processes
                            .iter()
                            .find(|process| process.bundle_id.as_deref() == Some(&bundle))
                            .map(|process| process.pid);
                        match running {
                            // A launch without KillExisting keeps a running
                            // instance and answers its pid, as DVT did on
                            // iOS 26.6.2.
                            Some(pid) if !kill_existing => Reply::Data(Some(pid_value(pid))),
                            _ => {
                                dvt.processes.retain(|process| {
                                    process.bundle_id.as_deref() != Some(&bundle)
                                });
                                let pid = dvt.next_pid;
                                dvt.next_pid += 1;
                                dvt.processes.push(FakeProcess {
                                    pid,
                                    name: executable.clone(),
                                    bundle_id: Some(bundle.clone()),
                                    path: format!(
                                        "/var/containers/Bundle/Application/PLACEHOLDER/{executable}.app/{executable}"
                                    ),
                                });
                                if bundle == fake_fixture::SWIFTUI
                                    && let Some(fixture) = self.fixture().as_mut()
                                {
                                    let environment = match args.get(2) {
                                        Some(Arg::Archived(Value::Dictionary(environment))) => {
                                            Some(environment)
                                        }
                                        _ => None,
                                    };
                                    fixture.launch(environment);
                                }
                                Reply::Data(Some(pid_value(pid)))
                            }
                        }
                    }
                    _ => Reply::Raw(ns_error_archive(
                        "FBSOpenApplicationServiceErrorDomain",
                        4,
                        &format!("The request to open \"{bundle}\" failed."),
                    )),
                }
            }
            (PROCESS_CONTROL, SEND_SIGNAL) => match args.get(1) {
                Some(Arg::Archived(Value::Integer(pid))) => {
                    let pid = pid.as_unsigned().unwrap_or_default();
                    dvt.processes
                        .retain(|process| u64::from(process.pid) != pid);
                    drop(dvt);
                    let runner = self.runner_state().running.as_ref().map(|r| r.pid);
                    if runner.is_some_and(|runner| u64::from(runner) == pid) {
                        self.kill_runner();
                    }
                    Reply::Data(None)
                }
                // A pid sent as a primitive stalled the phone's DVT service
                // and dropped its connections (S9).
                _ => return Err(()),
            },
            (SCREENSHOT, TAKE_SCREENSHOT) => {
                // The capture itself is served by `serve_dvt`, after its delay.
                return Ok(Some(Reply::Screenshot));
            }
            (DEVICE_INFO, RUNNING_PROCESSES) => Reply::Data(Some(Value::Array(
                dvt.processes.iter().map(process_value).collect(),
            ))),
            (DEVICE_INFO, IS_RUNNING_PID) => {
                let pid = match args.first() {
                    Some(Arg::Archived(Value::Integer(pid))) => pid.as_unsigned(),
                    _ => None,
                };
                Reply::Data(Some(Value::Boolean(
                    dvt.processes
                        .iter()
                        .any(|process| Some(u64::from(process.pid)) == pid),
                )))
            }
            _ => Reply::Data(None),
        };
        Ok(Some(reply))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn rsd_port(&self) -> u16 {
        RSD_PORT
    }

    /// The port of the service named, when the device lists it.
    pub(crate) fn port(&self, name: &str) -> Option<u16> {
        self.services
            .iter()
            .find(|(service, _, _)| service == name)
            .map(|(_, port, _)| *port)
    }

    /// Serves every connection to the service named with `handler`.
    pub(crate) fn serve(&self, name: &str, handler: Handler) {
        let port = self.port(name).expect("a listed service");
        self.handlers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(port, handler);
    }

    /// The ports connected to so far, in order.
    pub(crate) fn connections(&self) -> Vec<u16> {
        self.state().connections.clone()
    }

    /// Tunnels opened so far.
    pub(crate) fn opens(&self) -> u32 {
        self.state().opens
    }

    /// Tunnels the driver closed so far.
    pub(crate) fn closed(&self) -> u32 {
        self.state().closed
    }

    /// Drops the serving tunnel, as jktcp's dies with its adapter; the
    /// device stays and a new tunnel serves.
    pub(crate) fn drop_tunnel(&self) {
        let mut state = self.state();
        self.next_generation(&mut state);
    }

    /// Takes the device away: its tunnel drops and no new one opens, and
    /// every connection through usbmuxd closes.
    pub(crate) fn unplug(&self) {
        let mut state = self.state();
        self.next_generation(&mut state);
        state.gone = true;
        drop(state);
        self.pulls.send_modify(|pulls| *pulls += 1);
    }

    /// Whether the device is away.
    pub(crate) fn gone(&self) -> bool {
        self.state().gone
    }

    /// Whether lockdown's PasswordProtected reads true.
    pub(crate) fn locked(&self) -> bool {
        self.link().locked
    }

    /// Ends the serving tunnel: new connections through it fail and the
    /// open ones close, as jktcp's do once its adapter is gone.
    fn next_generation(&self, state: &mut State) {
        state.generation += 1;
        self.generations.send_replace(state.generation);
    }

    /// Brings the device back, under a new usbmuxd number.
    pub(crate) fn plug_in(&self) {
        let mut state = self.state();
        if state.gone {
            state.replugs += 1;
        }
        state.gone = false;
    }

    /// usbmuxd's number for the device now.
    pub(crate) fn usb_id(&self) -> u32 {
        1 + self.state().replugs
    }

    /// Fails as usbmuxd does a connection to a device number it no longer
    /// lists, when `usb_id` is not the device's now.
    pub(crate) fn check_usb_id(&self, usb_id: Option<u32>) -> std::result::Result<(), String> {
        match usb_id {
            Some(id) if id != self.usb_id() => Err("bad device".into()),
            _ => Ok(()),
        }
    }

    /// Makes RSD accept connections and never answer them.
    pub(crate) fn silence_rsd(&self) {
        self.state().rsd_silent = true;
    }

    /// RSD's handshake as one HTTP/2 DATA frame on the root stream: an XPC
    /// message whose dictionary lists every service with its port.
    fn handshake_frame(&self) -> Vec<u8> {
        let mut services = Dictionary::new();
        for (name, port, entry) in &self.services {
            let mut properties = Dictionary::new();
            for key in ["UsesRemoteXPC", "Features", "ServiceVersion"] {
                if let Some(value) = entry.get(key) {
                    properties.insert(key.to_owned(), value.clone());
                }
            }
            let mut service = Dictionary::new();
            service.insert(
                "Entitlement".to_owned(),
                entry.get("Entitlement").cloned().expect("an entitlement"),
            );
            service.insert("Port".to_owned(), Value::String(port.to_string()));
            service.insert("Properties".to_owned(), Value::Dictionary(properties));
            services.insert(name.clone(), Value::Dictionary(service));
        }
        let mut root = Dictionary::new();
        root.insert("MessageType".into(), Value::String("Handshake".into()));
        root.insert("MessagingProtocolVersion".into(), Value::Integer(7.into()));
        root.insert("UUID".into(), Value::String("placeholder-rsd-uuid".into()));
        root.insert(
            "Properties".into(),
            Value::Dictionary(self.properties.clone()),
        );
        root.insert("Services".into(), Value::Dictionary(services));
        let body = XPCMessage::new(None, Some(XPCObject::from(Value::Dictionary(root))), None)
            .encode(0)
            .expect("the handshake encodes");
        let length = u32::try_from(body.len()).expect("a small handshake");
        let mut frame = length.to_be_bytes()[1..].to_vec();
        frame.extend_from_slice(&[0x00, 0x00]);
        frame.extend_from_slice(&1u32.to_be_bytes());
        frame.extend_from_slice(&body);
        frame
    }
}

/// DVT's first message on a new connection: the services it publishes, on
/// the control channel, which `idevice`'s client keeps for
/// `read_message(0)`.
pub(crate) fn capabilities() -> Vec<u8> {
    let mut services = Dictionary::new();
    for service in [
        "com.apple.instruments.server.services.processcontrol",
        "com.apple.instruments.server.services.deviceinfo",
        "com.apple.instruments.server.services.screenshot",
    ] {
        services.insert(service.to_owned(), Value::Integer(1.into()));
    }
    Message::new(
        MessageHeader::new(0, 1, 1, 0, 0, false),
        PayloadHeader::method_invocation(),
        Some(Aux::from_values(vec![AuxValue::archived_value(
            Value::Dictionary(services),
        )])),
        Some(Value::String("_notifyOfPublishedCapabilities:".into())),
    )
    .serialize()
}

enum Reply {
    /// Data to archive into the reply, or none for an empty one.
    Data(Option<Value>),
    /// An archive written as it is, such as an `NSError`.
    Raw(Vec<u8>),
    /// The screen, captured after the capture delay.
    Screenshot,
}

fn pid_value(pid: u32) -> Value {
    Value::Integer(i64::from(pid).into())
}

fn process_value(process: &FakeProcess) -> Value {
    let mut entry = Dictionary::new();
    entry.insert("pid".into(), pid_value(process.pid));
    entry.insert("name".into(), Value::String(process.name.clone()));
    entry.insert("realAppName".into(), Value::String(process.path.clone()));
    entry.insert(
        "isApplication".into(),
        Value::Boolean(process.bundle_id.is_some()),
    );
    if let Some(bundle_id) = &process.bundle_id {
        entry.insert("bundleIdentifier".into(), Value::String(bundle_id.clone()));
    }
    Value::Dictionary(entry)
}

/// An `NSError` as `NSKeyedArchiver` archives it, with its domain, code and
/// a localized description in its user info.
pub(crate) fn ns_error_archive(domain: &str, code: i64, description: &str) -> Vec<u8> {
    let uid = |index: u64| Value::Uid(plist::Uid::new(index));
    let class = |name: &str| {
        let mut class = Dictionary::new();
        class.insert("$classname".into(), Value::String(name.into()));
        class.insert(
            "$classes".into(),
            Value::Array(vec![
                Value::String(name.into()),
                Value::String("NSObject".into()),
            ]),
        );
        Value::Dictionary(class)
    };
    let mut error = Dictionary::new();
    error.insert("$class".into(), uid(7));
    error.insert("NSCode".into(), Value::Integer(code.into()));
    error.insert("NSDomain".into(), uid(2));
    error.insert("NSUserInfo".into(), uid(3));
    let mut info = Dictionary::new();
    info.insert("$class".into(), uid(6));
    info.insert("NS.keys".into(), Value::Array(vec![uid(4)]));
    info.insert("NS.objects".into(), Value::Array(vec![uid(5)]));
    let mut top = Dictionary::new();
    top.insert("root".into(), uid(1));
    let mut archive = Dictionary::new();
    archive.insert("$archiver".into(), Value::String("NSKeyedArchiver".into()));
    archive.insert("$version".into(), Value::Integer(100000.into()));
    archive.insert("$top".into(), Value::Dictionary(top));
    archive.insert(
        "$objects".into(),
        Value::Array(vec![
            Value::String("$null".into()),
            Value::Dictionary(error),
            Value::String(domain.into()),
            Value::Dictionary(info),
            Value::String("NSLocalizedDescription".into()),
            Value::String(description.into()),
            class("NSDictionary"),
            class("NSError"),
        ]),
    );
    let mut bytes = Vec::new();
    plist::to_writer_binary(&mut bytes, &Value::Dictionary(archive)).expect("archives");
    bytes
}

/// `outputReceived:fromProcess:atTime:`, which process control sends on its
/// channel `channel` as the process `pid` prints `line`: a message of the
/// device's own, conversation index 0, expecting no reply, which DTX writes
/// on the negated channel code.
fn output_bytes(channel: i32, line: &str, pid: &Value) -> Vec<u8> {
    Message::new(
        MessageHeader::new(0, 1, 7, 0, -channel, false),
        PayloadHeader::method_invocation(),
        Some(Aux::from_values(vec![
            AuxValue::archived_value(Value::String(line.to_owned())),
            AuxValue::archived_value(pid.clone()),
            AuxValue::archived_value(Value::Integer(0.into())),
        ])),
        Some(Value::String("outputReceived:fromProcess:atTime:".into())),
    )
    .serialize()
}

/// A DTX reply to the call `identifier` on `channel`, with its archived
/// data, empty for an acknowledgement.
fn reply_bytes(identifier: u32, channel: i32, archived: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(48 + archived.len());
    out.extend_from_slice(&0x1F3D_5B79u32.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(16 + archived.len() as u32).to_le_bytes());
    out.extend_from_slice(&identifier.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&channel.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(if archived.is_empty() { 0 } else { 3 });
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(archived.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(archived);
    out
}

fn arg(value: &AuxValue) -> Arg {
    match value {
        AuxValue::Array(bytes) => ns_keyed_archive::decode::from_bytes(bytes)
            .map(Arg::Archived)
            .unwrap_or(Arg::Other),
        AuxValue::U32(value) => Arg::Primitive(i64::from(*value)),
        AuxValue::I64(value) => Arg::Primitive(*value),
        AuxValue::String(text) => Arg::Text(text.clone()),
        _ => Arg::Other,
    }
}

/// Serves one DVT connection: its capabilities first, then channels and
/// the calls on them, until the driver closes it or the device does.
pub(crate) async fn serve_dvt(device: Arc<FakeDevice>, stream: DuplexStream) {
    let connection = device.capture_connection(Capture::Dvt.index());
    let (mut reader, mut writer) = tokio::io::split(stream);
    if writer.write_all(&capabilities()).await.is_err() {
        return;
    }
    let mut channels: HashMap<i32, String> = HashMap::new();
    loop {
        let Ok(message) = Message::from_reader(&mut reader).await else {
            return;
        };
        let header = message.message_header.serialize();
        let identifier = u32::from_le_bytes(header[16..20].try_into().expect("4 bytes"));
        // A call comes on its channel's code, which the reader negates.
        let code = -message.message_header.channel;
        let selector = message
            .data
            .as_ref()
            .and_then(Value::as_string)
            .unwrap_or_default()
            .to_owned();
        let args: Vec<Arg> = message
            .aux
            .as_ref()
            .map(|aux| aux.values.iter().map(arg).collect())
            .unwrap_or_default();
        let launch = selector == LAUNCH;
        let reply = if code == 0 && selector == "_requestChannelWithCode:identifier:" {
            if let (Some(Arg::Primitive(channel)), Some(Arg::Archived(Value::String(name)))) =
                (args.first(), args.get(1))
            {
                channels.insert(*channel as i32, name.clone());
            }
            Some(Reply::Data(None))
        } else {
            let service = channels.get(&code).cloned().unwrap_or_default();
            match device.answer(&service, &selector, args) {
                Ok(reply) => reply,
                Err(()) => return,
            }
        };
        let reply = match reply {
            Some(Reply::Screenshot) => match device.capture(Capture::Dvt.index(), connection).await
            {
                Some(png) => Some(Reply::Data(Some(Value::Data(png)))),
                None => return,
            },
            other => other,
        };
        if launch && let Some(Reply::Data(Some(pid))) = &reply {
            for line in device.launch_output() {
                if writer
                    .write_all(&output_bytes(code, &line, pid))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        let archived = match reply {
            None => continue,
            Some(Reply::Screenshot) => unreachable!("captured above"),
            Some(Reply::Data(None)) => Vec::new(),
            Some(Reply::Data(Some(data))) => {
                ns_keyed_archive::encode::encode_to_bytes(data).expect("the reply archives")
            }
            Some(Reply::Raw(raw)) => raw,
        };
        if writer
            .write_all(&reply_bytes(identifier, code, &archived))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Reads and drops what the other end writes until it closes.
pub(crate) async fn drain(mut stream: DuplexStream) {
    let mut buffer = [0u8; 4096];
    while matches!(stream.read(&mut buffer).await, Ok(read) if read > 0) {}
}

/// The two addresses of every fake tunnel: documentation-range
/// placeholders, a device end and a host end.
pub(crate) const TUNNEL_ENDS: TunnelEnds = TunnelEnds {
    device: IpAddr::V6(Ipv6Addr::new(0xfd00, 0xdb8, 0, 0, 0, 0, 0, 1)),
    host: IpAddr::V6(Ipv6Addr::new(0xfd00, 0xdb8, 0, 0, 0, 0, 0, 2)),
};

/// Opens fake tunnels to a [`FakeDevice`].
pub(crate) struct FakeOpener {
    device: Arc<FakeDevice>,
    /// The usbmuxd number it was made for, when it was made for an entry.
    usb_id: Option<u32>,
}

impl FakeOpener {
    pub(crate) fn new(device: &Arc<FakeDevice>) -> FakeOpener {
        FakeOpener {
            device: Arc::clone(device),
            usb_id: None,
        }
    }

    /// An opener for the device as usbmuxd numbered it, `usb_id`.
    pub(crate) fn for_entry(device: &Arc<FakeDevice>, usb_id: u32) -> FakeOpener {
        FakeOpener {
            device: Arc::clone(device),
            usb_id: Some(usb_id),
        }
    }
}

impl Opener for FakeOpener {
    type Provider = FakeProvider;

    async fn open(&self) -> std::result::Result<(FakeProvider, u16, TunnelEnds), String> {
        self.device
            .check_usb_id(self.usb_id)
            .map_err(|error| format!("CoreDeviceProxy: {error}"))?;
        let mut state = self.device.state();
        if state.gone {
            return Err("CoreDeviceProxy: the device is not in usbmuxd's listing".into());
        }
        state.opens += 1;
        Ok((
            FakeProvider {
                device: Arc::clone(&self.device),
                generation: state.generation,
            },
            RSD_PORT,
            self.device.tunnel_ends(),
        ))
    }

    async fn close(&self, provider: &mut FakeProvider) {
        let mut state = self.device.state();
        state.closed += 1;
        if provider.generation == state.generation {
            self.device.next_generation(&mut state);
        }
    }
}

/// Connections to the fake device's ports through one fake tunnel.
#[derive(Clone)]
pub(crate) struct FakeProvider {
    device: Arc<FakeDevice>,
    generation: u32,
}

impl fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeProvider")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl RsdProvider for FakeProvider {
    async fn connect_to_service_port(
        &mut self,
        port: u16,
    ) -> std::result::Result<Box<dyn ReadWrite>, IdeviceError> {
        let silent = {
            let mut state = self.device.state();
            if state.gone || state.generation != self.generation {
                return Err(IdeviceError::Socket(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "adapter closed",
                )));
            }
            state.connections.push(port);
            state.rsd_silent
        };
        let (client, mut server) = tokio::io::duplex(1 << 20);
        let server: Pin<Box<dyn Future<Output = ()> + Send>> = if port == RSD_PORT {
            let frame = (!silent).then(|| self.device.handshake_frame());
            Box::pin(async move {
                if let Some(frame) = frame {
                    let _ = server.write_all(&frame).await;
                }
                drain(server).await;
            })
        } else if port == RUNNER_PORT {
            // The runner is on the tunnel only when it was told to bind the
            // tunnel's address; one on the loopback is not reachable here.
            match self.device.runner() {
                Some(runner) if runner.bound.is_some() => {
                    self.device.runner_state().connections += 1;
                    Box::pin(crate::macos::fake_runner::serve_runner(
                        Arc::clone(&self.device),
                        server,
                        runner,
                    ))
                }
                _ => {
                    return Err(IdeviceError::Socket(std::io::Error::new(
                        std::io::ErrorKind::ConnectionRefused,
                        "connection refused",
                    )));
                }
            }
        } else {
            let handler = self
                .device
                .handlers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&port)
                .cloned();
            match handler {
                Some(handler) => handler(server),
                None if Some(port) == self.device.port(services::DVT) => {
                    Box::pin(serve_dvt(Arc::clone(&self.device), server))
                }
                None if Some(port) == self.device.port(services::HID_UNIVERSAL) => Box::pin(
                    serve_xpc(Arc::clone(&self.device), server, XpcService::HidUniversal),
                ),
                None if Some(port) == self.device.port(services::HID_INDIGO) => Box::pin(
                    serve_xpc(Arc::clone(&self.device), server, XpcService::HidIndigo),
                ),
                None if Some(port) == self.device.port(services::SCREEN_CAPTURE) => Box::pin(
                    serve_xpc(Arc::clone(&self.device), server, XpcService::ScreenCapture),
                ),
                None if Some(port) == self.device.port(DISPLAY) => Box::pin(serve_xpc(
                    Arc::clone(&self.device),
                    server,
                    XpcService::Display,
                )),
                None => Box::pin(drain(server)),
            }
        };
        // The connection lives as long as its tunnel does.
        let mut generations = self.device.generations.subscribe();
        let generation = self.generation;
        tokio::spawn(async move {
            tokio::select! {
                () = server => {}
                () = async {
                    while *generations.borrow_and_update() == generation {
                        if generations.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                } => {}
            }
        });
        Ok(Box::new(client))
    }
}

/// A mounter whose ways of mounting do what the test says, and whose image
/// mounter lists the image once one of them mounted it. Clones share the
/// image's state, so a fake host can list what a fake mount did.
#[derive(Clone)]
pub(crate) struct FakeMounter {
    mounted: Arc<Mutex<bool>>,
    pub(crate) idevice: std::result::Result<(), String>,
    pub(crate) idevice_hangs: bool,
    /// Whether idevice's success mounts the image; a hollow one leaves the
    /// image mounter listing none.
    pub(crate) idevice_mounts: bool,
    pub(crate) devicectl: std::result::Result<(), String>,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl FakeMounter {
    pub(crate) fn new(
        mounted: bool,
        idevice: std::result::Result<(), String>,
        devicectl: std::result::Result<(), String>,
    ) -> FakeMounter {
        FakeMounter {
            mounted: Arc::new(Mutex::new(mounted)),
            idevice,
            idevice_hangs: false,
            idevice_mounts: true,
            devicectl,
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// What was asked, in order: images, idevice, devicectl.
    pub(crate) fn calls(&self) -> Vec<&'static str> {
        self.calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The image mounter's listing as it is now.
    pub(crate) fn listing(&self) -> Vec<Value> {
        if *self
            .mounted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            recorded_images()
        } else {
            Vec::new()
        }
    }

    fn call(&self, what: &'static str) {
        self.calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(what);
    }

    fn mount(&self) {
        *self
            .mounted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
    }

    /// Unmounts the image, as a restart does.
    pub(crate) fn unmount(&self) {
        *self
            .mounted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
    }
}

impl Mounter for FakeMounter {
    async fn images(&self) -> std::result::Result<Vec<Value>, String> {
        self.call("images");
        Ok(self.listing())
    }

    async fn mount_with_idevice(&self) -> std::result::Result<(), String> {
        self.call("idevice");
        if self.idevice_hangs {
            std::future::pending::<()>().await;
        }
        if self.idevice.is_ok() && self.idevice_mounts {
            self.mount();
        }
        self.idevice.clone()
    }

    async fn mount_with_devicectl(&self) -> std::result::Result<(), String> {
        self.call("devicectl");
        if self.devicectl.is_ok() {
            self.mount();
        }
        self.devicectl.clone()
    }
}

/// The fake device's usbmuxd side: lockdown's lock and the installation
/// proxy.
pub(crate) struct FakeLink {
    device: Arc<FakeDevice>,
    usb_id: Option<u32>,
}

impl FakeLink {
    /// A link to the device as usbmuxd numbered it, `usb_id`.
    pub(crate) fn for_entry(device: &Arc<FakeDevice>, usb_id: u32) -> FakeLink {
        FakeLink {
            device: Arc::clone(device),
            usb_id: Some(usb_id),
        }
    }
}

impl Link for FakeLink {
    async fn password_protected(&self) -> std::result::Result<bool, String> {
        self.device.check_usb_id(self.usb_id)?;
        let mut link = self.device.link();
        link.lock_reads += 1;
        Ok(link.locked)
    }

    async fn install(&self, app: &Path) -> std::result::Result<(), String> {
        let failure = self.device.link().install_failure.clone();
        if let Some(reason) = failure {
            return Err(reason);
        }
        let bundle = crate::bundle::inspect(app)?;
        self.device
            .install_app(&bundle.bundle_id, &bundle.executable);
        if bundle.bundle_id == RUNNER_BUNDLE_ID {
            // The fake runner says hello with the version its bundle names.
            let info: Dictionary = plist::from_file(app.join("Info.plist"))
                .map_err(|error| format!("the runner's Info.plist: {error}"))?;
            let version = info
                .get("CFBundleShortVersionString")
                .and_then(Value::as_string)
                .unwrap_or("0.0.0")
                .to_owned();
            self.device.runner_state().installed = Some(version);
        }
        self.device.link().installs.push(app.to_owned());
        Ok(())
    }

    async fn installed(&self, bundle_id: &str) -> std::result::Result<bool, String> {
        Ok(self.device.dvt().apps.contains_key(bundle_id))
    }

    async fn screen(&self) -> std::result::Result<crate::model::Screen, String> {
        // The iPhone SE (3rd generation)'s, as lockdown gave them.
        Ok(crate::model::Screen {
            width: 750,
            height: 1334,
            scale: 2.0,
        })
    }

    async fn connect(&self, port: u16) -> std::result::Result<Box<dyn ReadWrite>, String> {
        self.device
            .check_usb_id(self.usb_id)
            .map_err(|error| format!("usbmuxd's Connect to port {port}: {error}"))?;
        if self.device.state().gone {
            return Err(format!(
                "usbmuxd's Connect to port {port}: the device is not in usbmuxd's listing"
            ));
        }
        let runner = self.device.runner();
        match runner {
            // A runner bound to the tunnel's address is not on the loopback
            // usbmuxd's `Connect` reaches.
            Some(runner) if port == RUNNER_PORT && runner.bound.is_none() => {
                self.device.runner_state().connections += 1;
                let (client, server) = tokio::io::duplex(1 << 20);
                tokio::spawn(crate::macos::fake_runner::serve_runner(
                    Arc::clone(&self.device),
                    server,
                    runner,
                ));
                Ok(Box::new(client))
            }
            _ => Err(format!(
                "usbmuxd's Connect to port {port}: the device refused the connection"
            )),
        }
    }
}
