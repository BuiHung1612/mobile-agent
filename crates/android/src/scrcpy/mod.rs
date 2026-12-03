//! A change signal from scrcpy's server, for devices that have no frame
//! stream of their own (a physical Android device, an emulator without its
//! controller).
//!
//! The server is scrcpy's, pushed from a scrcpy installation and run as the
//! shell user with `app_process`, as the agent is, with audio and control
//! off: it only encodes the display. [`stream`] describes what it sends.
//! The driver does not decode the video: a packet is a frame the display
//! posted, so each one counts as a changed frame for the mirror's settle and
//! for `frameChangeMs`, and a screenshot of the latest frame is the agent's.
//!
//! Corners cut, since there are no pixels to look at (see `ponytail:` in
//! [`Link::note`]):
//!
//! - a frame whose content equals the one before it, which the emulator's
//!   hash would call unchanged, counts as a change;
//! - the status bar is not left out, so its clock is one change a minute.
//!
//! The server is optional. Without one (no scrcpy installed, the setting
//! off), or when it fails, the session goes on without frames, as before.

pub mod stream;

use std::ffi::OsString;
use std::io::Read;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use mirror::backend::{FrameMeta, StreamItem, Timed};
use protocol::message::Rotation;

use self::stream::{CODEC_H264, Error, Item, Reader};
use crate::adb::{Device, ShellPacket};

/// Names the setting: `auto` (the default) or `off`.
pub const FRAMES_VAR: &str = "MOBILE_AGENT_ANDROID_FRAMES";

/// Names the server's jar, when it is not where scrcpy installs it. scrcpy's
/// own variable, `SCRCPY_SERVER_PATH`, is honored too.
pub const SERVER_VAR: &str = "MOBILE_AGENT_SCRCPY_SERVER";

/// Where scrcpy packages install the server, after the variables.
const SERVER_PLACES: &[&str] = &[
    "/opt/homebrew/share/scrcpy/scrcpy-server",
    "/usr/local/share/scrcpy/scrcpy-server",
    "/usr/share/scrcpy/scrcpy-server",
    "/snap/scrcpy/current/usr/local/share/scrcpy/scrcpy-server",
];

/// The longest side of the video, which only has to be big enough for the
/// encoder to see changes; a screenshot is the agent's.
const MAX_SIZE: u32 = 720;
const MAX_FPS: u32 = 30;

/// How long a start waits for the server to answer the connection.
const CONNECT_WITHIN: Duration = Duration::from_secs(4);

/// How long the pump sleeps on a socket before it looks at `stop`.
const POLL: Duration = Duration::from_millis(250);

/// How long a failed start waits before trying again, and how many starts in
/// a row may fail before the stream is given up.
const RETRY_AFTER: Duration = Duration::from_secs(1);
const MAX_FAILURES: u32 = 3;

/// How the session gets frames from scrcpy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// Look for the server's jar and use it when there is one.
    #[default]
    Auto,
    /// Never.
    Off,
    /// Use this jar.
    Jar(PathBuf),
}

impl Choice {
    /// The setting the environment gives: `off` in [`FRAMES_VAR`], else the
    /// jar [`SERVER_VAR`] names, else `Auto`.
    pub fn from_env() -> Choice {
        Choice::from_vars(
            std::env::var(FRAMES_VAR).ok().as_deref(),
            std::env::var_os(SERVER_VAR),
        )
    }

    fn from_vars(frames: Option<&str>, server: Option<OsString>) -> Choice {
        if frames.is_some_and(|v| v.eq_ignore_ascii_case("off")) {
            return Choice::Off;
        }
        match server.filter(|s| !s.is_empty()) {
            Some(jar) => Choice::Jar(PathBuf::from(jar)),
            None => Choice::Auto,
        }
    }

    /// The jar to push, if the choice and the machine give one.
    pub fn jar(&self) -> Option<PathBuf> {
        match self {
            Choice::Off => None,
            Choice::Jar(jar) => jar.is_file().then(|| jar.clone()),
            Choice::Auto => first_file(
                std::env::var_os("SCRCPY_SERVER_PATH")
                    .map(PathBuf::from)
                    .into_iter()
                    .chain(SERVER_PLACES.iter().map(PathBuf::from)),
            ),
        }
    }
}

fn first_file(places: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    places.into_iter().find(|p| p.is_file())
}

/// Where the jar goes on the device: by size, so that the next start finds
/// it there. adbd widens the mode as the agent's push describes; the file is
/// the shell user's own.
fn remote_jar(len: u64) -> String {
    format!("/data/local/tmp/mobile-agent-scrcpy-{len}.jar")
}

/// The version a server jar says it is, from the error it gives a client of
/// another version: `The server version (4.1) does not match the client (0)`.
/// The server only starts for its own version, and has no flag to print it.
pub fn version_from_mismatch(output: &str) -> Option<String> {
    let rest = output.split("The server version (").nth(1)?;
    let version = rest.split(')').next()?;
    (!version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
    .then(|| version.to_owned())
}

/// The shell command that runs the server for `version`, listening on the
/// abstract socket `scrcpy_<scid>`.
pub fn server_command(remote: &str, version: &str, scid: u32) -> String {
    format!(
        "CLASSPATH={remote} app_process / com.genymobile.scrcpy.Server {version} \
         scid={scid:08x} log_level=error audio=false control=false tunnel_forward=true \
         video_codec=h264 max_size={MAX_SIZE} max_fps={MAX_FPS} \
         send_dummy_byte=true send_device_meta=false cleanup=false"
    )
}

/// What the start of the stream came to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Start {
    Pending,
    Ready,
    Failed(String),
}

/// What the pump shares with the session.
struct Shared {
    latest: Mutex<Option<FrameMeta>>,
    received: AtomicU64,
    error: Mutex<Option<String>>,
    start: Mutex<Start>,
    started: Condvar,
}

impl Shared {
    fn set_start(&self, to: Start) {
        *self.start.lock().unwrap_or_else(PoisonError::into_inner) = to;
        self.started.notify_all();
    }

    fn fail(&self, message: String) {
        *self.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(message);
    }
}

/// A running scrcpy stream. Clones share it.
#[derive(Clone)]
pub struct Link {
    shared: Arc<Shared>,
}

impl Link {
    /// Starts the stream on its own thread and returns at once: pushing the
    /// jar and starting the server overlap what else the session does.
    /// Frames go to `items` as the emulator's do; `stop` ends the stream.
    pub fn start(
        device: Device,
        jar: PathBuf,
        items: Sender<Timed<StreamItem>>,
        stop: Arc<AtomicBool>,
    ) -> Link {
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            received: AtomicU64::new(0),
            error: Mutex::new(None),
            start: Mutex::new(Start::Pending),
            started: Condvar::new(),
        });
        let link = Link {
            shared: Arc::clone(&shared),
        };
        let spawned = std::thread::Builder::new()
            .name("android-scrcpy".into())
            .spawn(move || run(&device, &jar, &shared, &items, &stop));
        if let Err(e) = spawned {
            link.shared.fail(format!("cannot start the thread: {e}"));
            link.shared.set_start(Start::Failed(e.to_string()));
        }
        link
    }

    /// Waits up to `within` for the stream's first session packet; `true`
    /// when frames are coming, `false` when the start failed or took longer.
    pub fn wait_ready(&self, within: Duration) -> bool {
        let guard = self
            .shared
            .start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = self
            .shared
            .started
            .wait_timeout_while(guard, within, |s| *s == Start::Pending)
            .unwrap_or_else(PoisonError::into_inner);
        *guard == Start::Ready
    }

    pub fn latest(&self) -> Option<FrameMeta> {
        *self
            .shared
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Frames (and sessions) received so far.
    pub fn received(&self) -> u64 {
        self.shared.received.load(Ordering::SeqCst)
    }

    /// The last failure, which the stream starts again after.
    pub fn error(&self) -> Option<String> {
        self.shared
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Records why the stream is given up on.
    pub fn abandon(&self, why: &str) {
        self.shared.fail(why.to_owned());
        self.shared.set_start(Start::Failed(why.to_owned()));
    }

    /// Records a change at `at` in a video of `width` by `height`.
    // ponytail: no pixels are decoded, so every packet is a change and the
    // hash only has to differ from the last one; decode and hash like the
    // emulator's frames (status bar left out) if false changes show up.
    fn note(&self, seq: u64, at: Instant, width: u32, height: u32) -> FrameMeta {
        let meta = FrameMeta {
            seq,
            at,
            hash: seq
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(u64::from(width) << 32 | u64::from(height)),
            width,
            height,
            rotation: Rotation::R0,
        };
        *self
            .shared
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(meta);
        self.shared.received.fetch_add(1, Ordering::SeqCst);
        meta
    }
}

/// Starts the stream, again after it ends, until `stop` or too many failed
/// starts in a row.
fn run(
    device: &Device,
    jar: &Path,
    shared: &Arc<Shared>,
    items: &Sender<Timed<StreamItem>>,
    stop: &AtomicBool,
) {
    let link = Link {
        shared: Arc::clone(shared),
    };
    let mut failures = 0;
    let mut seq = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let result = connect(device, jar, stop).and_then(|(reader, _server)| {
            failures = 0;
            pump(reader, &link, &mut seq, items, stop)
        });
        match result {
            Err(Error::Stopped) => break,
            Err(e) => {
                shared.fail(e.to_string());
                failures += 1;
                if failures >= MAX_FAILURES {
                    shared.set_start(Start::Failed(e.to_string()));
                    return;
                }
                std::thread::sleep(RETRY_AFTER);
            }
            Ok(()) => {}
        }
    }
    shared.set_start(Start::Failed("stopped".into()));
}

/// Reads the stream until it breaks: each session and each frame becomes a
/// changed frame on `items`.
fn pump(
    mut reader: Reader<TcpStream>,
    link: &Link,
    seq: &mut u64,
    items: &Sender<Timed<StreamItem>>,
    stop: &AtomicBool,
) -> Result<(), Error> {
    let codec = reader.codec(stop)?;
    if codec != CODEC_H264 {
        return Err(Error::Protocol(format!("codec {codec:#x}, not h264")));
    }
    let (mut width, mut height) = (0, 0);
    loop {
        match reader.next(stop)? {
            Item::Config => continue,
            Item::Session {
                width: w,
                height: h,
            } => {
                (width, height) = (w, h);
                *seq += 1;
                let meta = link.note(*seq, Instant::now(), width, height);
                link.shared.set_start(Start::Ready);
                send(items, meta)?;
            }
            Item::Frame { .. } => {
                if width == 0 {
                    return Err(Error::Protocol("a frame before a session".into()));
                }
                *seq += 1;
                let at = Instant::now();
                send(items, link.note(*seq, at, width, height))?;
            }
        }
    }
}

fn send(items: &Sender<Timed<StreamItem>>, meta: FrameMeta) -> Result<(), Error> {
    items
        .send(Timed {
            at: meta.at,
            item: StreamItem::Frame(meta),
        })
        // Nothing reads the items any more: the session is gone.
        .map_err(|_| Error::Stopped)
}

/// The forward and the server's command, until dropped.
struct Server {
    device: Device,
    host: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.device.remove_forward(&self.host);
    }
}

fn adb_error(e: impl std::fmt::Display) -> Error {
    Error::Protocol(format!("adb: {e}"))
}

/// The versions of the jars seen, by the jar's path and size: asking the
/// server costs an `app_process` start.
fn versions() -> &'static Mutex<Vec<(PathBuf, u64, String)>> {
    static VERSIONS: OnceLock<Mutex<Vec<(PathBuf, u64, String)>>> = OnceLock::new();
    VERSIONS.get_or_init(Mutex::default)
}

/// Pushes the jar, starts the server and connects to its video socket.
fn connect(
    device: &Device,
    jar: &Path,
    stop: &AtomicBool,
) -> Result<(Reader<TcpStream>, Server), Error> {
    let len = std::fs::metadata(jar)
        .map_err(|e| Error::Protocol(format!("{}: {e}", jar.display())))?
        .len();
    let remote = remote_jar(len);
    let present = device
        .shell(&format!("wc -c < {remote}"))
        .map(|out| out.stdout_text().trim() == len.to_string())
        .unwrap_or(false);
    if !present {
        device.push(jar, &remote, 0o644).map_err(adb_error)?;
    }
    let cached = versions()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(path, size, _)| path == jar && *size == len)
        .map(|(_, _, version)| version.clone());
    let version = match cached {
        Some(version) => version,
        None => {
            let out = device
                .shell(&format!(
                    "CLASSPATH={remote} app_process / com.genymobile.scrcpy.Server 0 2>&1"
                ))
                .map_err(adb_error)?;
            let text = format!("{}{}", out.stdout_text(), out.stderr_text());
            let version = version_from_mismatch(&text).ok_or_else(|| {
                Error::Protocol(format!(
                    "{} is not a scrcpy server jar: {}",
                    jar.display(),
                    text.lines().next().unwrap_or("no output")
                ))
            })?;
            versions()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((jar.to_owned(), len, version.clone()));
            version
        }
    };
    let scid = scid();
    let port = device
        .forward_tcp(&format!("localabstract:scrcpy_{scid:08x}"))
        .map_err(adb_error)?;
    let server = Server {
        device: device.clone(),
        host: format!("tcp:{port}"),
    };
    let mut shell = device
        .shell_stream(&server_command(&remote, &version, scid))
        .map_err(adb_error)?;
    let log = Arc::new(Mutex::new(String::new()));
    let drained = Arc::clone(&log);
    // The shell is held open until the server exits: closing it hangs the
    // server up. What it says is kept for the failure that follows.
    let _ = shell.set_read_timeout(None);
    let _ = std::thread::Builder::new()
        .name("android-scrcpy-log".into())
        .spawn(move || {
            while let Ok(Some(packet)) = shell.read_packet() {
                if let ShellPacket::Stdout(b) | ShellPacket::Stderr(b) = packet {
                    let mut log = drained.lock().unwrap_or_else(PoisonError::into_inner);
                    log.push_str(&String::from_utf8_lossy(&b));
                    let keep = log.len().saturating_sub(2000);
                    log.drain(..keep);
                }
            }
        });
    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        // adbd accepts the forward before the server listens, then closes:
        // a byte means the server is there.
        if let Ok(mut socket) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
            let mut dummy = [0u8; 1];
            if socket.read(&mut dummy).is_ok_and(|n| n == 1) {
                let _ = socket.set_read_timeout(Some(POLL));
                let _ = socket.set_nodelay(true);
                return Ok((Reader::new(socket), server));
            }
        }
        if started.elapsed() > CONNECT_WITHIN {
            let said = log.lock().unwrap_or_else(PoisonError::into_inner).clone();
            return Err(Error::Protocol(format!(
                "the scrcpy server did not answer within {} s: {}",
                CONNECT_WITHIN.as_secs(),
                said.lines().next().unwrap_or("it said nothing")
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A socket id of the launch: the server takes 31 bits.
fn scid() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    (nanos ^ std::process::id().rotate_left(16)) & 0x7fff_ffff
}

#[cfg(test)]
mod tests;
