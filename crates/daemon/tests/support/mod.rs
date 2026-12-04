//! Starts the daemon binary on a private socket directory with fake targets
//! and talks to it as the CLI does: one JSON line per request and one per
//! reply, over the Unix socket.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Map, Value, json};

/// The daemon binary under test.
pub const BIN: &str = env!("CARGO_BIN_EXE_mobipilot-daemon");

pub const SOCKET: &str = "daemon.sock";
pub const PID: &str = "daemon.pid";
pub const VERSION: &str = "daemon.version";

/// The fixture app every fake target has installed.
pub const APP: &str = "dev.mobipilot.fixture.expo";

/// The line the CLI sends for `snapshot -i` in the default session: its
/// fields in the order serde_json writes a map's, and an id as the CLI makes
/// them, `r` and the microseconds.
pub const INTERACTIVE_SNAPSHOT: &str =
    r#"{"action":"snapshot","id":"r123456","interactive":true,"session":"default"}"#;

/// The cells of the fixture's Big tab (`fixtures/CONTRACT.md`).
pub const BIG_CELLS: usize = 500;

/// What an interactive snapshot of the Big tab lists, each with a ref: the
/// cells and the five tab buttons.
pub const BIG_ELEMENTS: usize = BIG_CELLS + 5;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A private directory, removed on drop. Its path stays short, because a
/// socket path must fit in 103 bytes.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 60 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let dir = base.join(format!("mad-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the test directory can be created");
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How to start a daemon.
pub struct Builder {
    socket_dir: Option<PathBuf>,
    env: Vec<(String, String)>,
    removed: Vec<String>,
    args: Vec<String>,
    binary: Option<PathBuf>,
}

impl Builder {
    /// Fake targets as `MOBIPILOT_FAKE_TARGETS` lists them.
    pub fn fake(mut self, spec: &str) -> Builder {
        self.env
            .push(("MOBIPILOT_FAKE_TARGETS".into(), spec.into()));
        self
    }

    pub fn env(mut self, key: &str, value: &str) -> Builder {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Starts the daemon without `key` in its environment.
    pub fn without_env(mut self, key: &str) -> Builder {
        self.removed.push(key.into());
        self
    }

    pub fn arg(mut self, arg: &str) -> Builder {
        self.args.push(arg.into());
        self
    }

    /// Runs the daemon from `binary`, such as a copy installed outside the
    /// source tree, instead of the build's.
    pub fn binary(mut self, binary: &Path) -> Builder {
        self.binary = Some(binary.to_path_buf());
        self
    }

    /// Serves on `dir` instead of a fresh directory.
    pub fn socket_dir(mut self, dir: &Path) -> Builder {
        self.socket_dir = Some(dir.to_path_buf());
        self
    }

    /// Starts the daemon without waiting for its socket.
    pub fn spawn(self) -> Daemon {
        let (dir, temp) = match self.socket_dir {
            Some(dir) => (dir, None),
            None => {
                let temp = TempDir::new();
                (temp.path().to_path_buf(), Some(temp))
            }
        };
        let mut command = Command::new(self.binary.as_deref().unwrap_or(Path::new(BIN)));
        clean_env(&mut command);
        // Device drivers named beside fake targets register too, so a daemon
        // with fake targets serves them alone unless its test names drivers.
        if self
            .env
            .iter()
            .any(|(key, _)| key == "MOBIPILOT_FAKE_TARGETS")
        {
            command.env_remove("MOBIPILOT_DRIVERS");
        }
        command
            .arg("--socket-dir")
            .arg(&dir)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // A daemon a failed test leaves behind exits on its own.
        command.env("MOBIPILOT_IDLE_TIMEOUT_MS", "60000");
        for (key, value) in &self.env {
            command.env(key, value);
        }
        for key in &self.removed {
            command.env_remove(key);
        }
        let child = command.spawn().expect("the daemon binary starts");
        Daemon {
            dir,
            child,
            _temp: temp,
        }
    }

    /// Starts the daemon and waits until it accepts connections.
    pub fn start(self) -> Daemon {
        let mut daemon = self.spawn();
        daemon.wait_ready();
        daemon
    }
}

/// Removes every `MOBIPILOT_*` variable the developer's shell may carry,
/// so a test sees only what it sets, except `MOBIPILOT_DRIVERS`: a daemon
/// that serves the host's devices registers the drivers it names, and
/// without it every driver the host runs, so a run against the Simulator
/// alone (`MOBIPILOT_DRIVERS=simulator`) would still register the Android
/// driver, whose listing asks the adb server for its devices. A daemon with
/// fake targets goes without it ([`Builder::spawn`]).
pub fn clean_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("MOBIPILOT_") && name != "MOBIPILOT_DRIVERS" {
            command.env_remove(&key);
        }
    }
}

/// A daemon process on its own socket directory, killed on drop.
pub struct Daemon {
    pub dir: PathBuf,
    child: Child,
    _temp: Option<TempDir>,
}

impl Daemon {
    pub fn builder() -> Builder {
        Builder {
            socket_dir: None,
            env: Vec::new(),
            removed: Vec::new(),
            args: Vec::new(),
            binary: None,
        }
    }

    /// A daemon serving the fake targets `spec`.
    pub fn start(spec: &str) -> Daemon {
        Daemon::builder().fake(spec).start()
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join(SOCKET)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Waits until this daemon serves: its pid is in the pid file and the
    /// socket accepts connections. A daemon it replaces may still accept
    /// on the socket meanwhile. Fails the test with the daemon's error
    /// output if it exits first.
    pub fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let ours = self
                .file(PID)
                .is_some_and(|pid| pid.trim() == self.pid().to_string());
            if ours && UnixStream::connect(self.socket()).is_ok() {
                return;
            }
            if let Some(status) = self.child.try_wait().expect("the daemon can be polled") {
                panic!(
                    "the daemon exited with {status} before serving: {}",
                    self.stderr()
                );
            }
            assert!(
                Instant::now() < deadline,
                "the daemon did not serve within 10 s"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Sends one request and returns the reply.
    pub fn request(&self, request: Value) -> Value {
        request_at(&self.socket(), &request)
    }

    /// Waits up to `within` for the process to exit.
    pub fn wait_exit(&mut self, within: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().expect("the daemon can be polled") {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.child
            .try_wait()
            .expect("the daemon can be polled")
            .is_none()
    }

    /// What the daemon wrote to its error output, once it has exited.
    pub fn stderr(&mut self) -> String {
        let mut text = String::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut text);
        }
        text
    }

    /// Closes the reading end of the daemon's error output once the daemon
    /// has written its first line there, the one that says where it serves,
    /// as the death of the process that started the daemon does: whatever
    /// the daemon writes there afterwards meets a broken pipe.
    pub fn close_stderr(&mut self) {
        if let Some(stderr) = self.child.stderr.take() {
            let _ = BufReader::new(stderr).read_line(&mut String::new());
        }
    }

    pub fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(name)).ok()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Brings the only target of `daemon` to the fixture's Big tab as an agent
/// would: opens the fixture app, clicks the tab, waits for the screen to
/// settle and takes an interactive snapshot, which issues the screen's refs
/// and retires the Login screen's. Every snapshot after it is warm, as
/// [`check_big`] checks and the daemon's benchmarks time it.
pub fn open_big(daemon: &Daemon) {
    let opened = daemon.request(json!({"action": "open", "app": APP}));
    assert_eq!(opened["data"]["settled"], true, "{opened}");
    let clicked = daemon.request(json!({"action": "click", "target": "#tab-big"}));
    assert_eq!(clicked["success"], true, "{clicked}");
    let settled = daemon.request(json!({"action": "wait", "settle": true}));
    assert_eq!(settled["data"]["settled"], true, "{settled}");
    let first = daemon.request(json!({"action": "snapshot", "interactive": true}));
    assert_eq!(first["success"], true, "{first}");
}

/// Checks that `reply` is a warm interactive snapshot of the Big tab, the
/// reply the daemon's benchmarks time and write: it lists the cells and the
/// tabs, each with a ref, retires no ref and was served from the replica,
/// reading nothing from the target.
#[track_caller]
pub fn check_big(reply: &Value) {
    assert_eq!(reply["success"], true, "{reply}");
    let data = &reply["data"];
    let listing = data["snapshot"].as_str().unwrap_or_default();
    assert_eq!(
        cells(listing),
        BIG_CELLS,
        "a ref for every cell:\n{listing}"
    );
    assert_eq!(
        listing.lines().count(),
        BIG_ELEMENTS,
        "the cells and the tabs:\n{listing}"
    );
    let refs = data["refs"].as_object().map_or(0, Map::len);
    assert_eq!(refs, BIG_ELEMENTS, "a ref for every element listed");
    assert_eq!(data["removedRefs"], json!([]), "no ref retired");
    assert_eq!(
        data["servedFromReplica"], true,
        "a warm snapshot reads nothing from the target"
    );
}

/// Brings the only target of `daemon` to the fixture's Anim tab, whose
/// spinner turns, as an agent would: opens the fixture app, clicks the tab
/// and takes an interactive snapshot, which issues the tab's refs. On a fake
/// Simulator, whose windows send no change events, the frames go on
/// changing after every read of the tree, so a snapshot that comes a frame
/// interval or more after the read before it finds a frame newer than that
/// read, as [`check_anim`] checks and the daemon's benchmarks time it.
pub fn open_anim(daemon: &Daemon) {
    let opened = daemon.request(json!({"action": "open", "app": APP}));
    assert_eq!(opened["data"]["settled"], true, "{opened}");
    let clicked = daemon.request(json!({"action": "click", "target": "#tab-anim"}));
    assert_eq!(clicked["success"], true, "{clicked}");
    let first = daemon.request(json!({"action": "snapshot", "interactive": true}));
    assert_eq!(first["success"], true, "{first}");
}

/// Checks that `reply` is an interactive snapshot of the Anim tab with its
/// spinner turning, the reply the daemon's animating benchmark times: it
/// lists the Animate toggle, on, and the five tabs, each with a ref, retires
/// no ref, and read the target, whose frames had changed since its latest
/// read of the tree.
#[track_caller]
pub fn check_anim(reply: &Value) {
    assert_eq!(reply["success"], true, "{reply}");
    let data = &reply["data"];
    let listing = data["snapshot"].as_str().unwrap_or_default();
    let toggle = listing
        .lines()
        .find(|line| line.contains("id=anim-toggle"))
        .unwrap_or_else(|| panic!("the Animate toggle:\n{listing}"));
    assert!(
        toggle.contains("checked=true"),
        "the spinner turns: {toggle}"
    );
    let tabs = listing
        .lines()
        .filter(|line| line.contains("id=tab-"))
        .count();
    assert_eq!(tabs, 5, "the five tabs:\n{listing}");
    let refs = data["refs"].as_object().map_or(0, Map::len);
    assert_eq!(
        refs,
        listing.lines().count(),
        "a ref for every element listed:\n{listing}"
    );
    assert_eq!(data["removedRefs"], json!([]), "no ref retired");
    assert_eq!(
        data["servedFromReplica"], false,
        "the frames changed since the latest read: {reply}"
    );
}

/// The distinct `cell-N` identifiers a listing gives refs to.
pub fn cells(listing: &str) -> usize {
    let mut ids: Vec<&str> = listing
        .lines()
        .filter(|line| line.contains("ref=e"))
        .filter_map(|line| {
            let start = line.find("id=cell-")? + 3;
            line[start..].split([',', ']']).next()
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.len()
}

/// Sends one request line on a fresh connection and reads one reply line.
pub fn request_at(socket: &Path, request: &Value) -> Value {
    let reply = raw_request(socket, &request.to_string());
    serde_json::from_str(&reply).unwrap_or_else(|e| panic!("reply {reply:?} is not JSON: {e}"))
}

/// Sends `line` as it is and returns the reply line.
pub fn raw_request(socket: &Path, line: &str) -> String {
    let mut stream = UnixStream::connect(socket)
        .unwrap_or_else(|e| panic!("cannot connect to {}: {e}", socket.display()));
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("a read timeout can be set");
    stream
        .write_all(format!("{line}\n").as_bytes())
        .expect("the request is written");
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .expect("a reply line arrives");
    reply
}

/// The daemon's version as its version file records it: the crate version
/// and the executable's size and modification time in hex, so a rebuilt
/// binary reads as another version.
pub fn expected_version() -> String {
    let meta = std::fs::metadata(BIN).expect("the daemon binary exists");
    let mtime = meta
        .modified()
        .expect("the file system records modification times")
        .duration_since(UNIX_EPOCH)
        .expect("the binary is newer than 1970")
        .as_nanos();
    format!("{}+{:x}.{:x}", env!("CARGO_PKG_VERSION"), meta.len(), mtime)
}

/// Whether process `pid` exists.
pub fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
