//! Isolated fake daemon used by host benchmarks and integration tests.
use crate::cli::CliConfig;
use serde_json::Value;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A private socket directory whose daemon serves the fake targets `fake`
/// (`MOBIPILOT_FAKE_TARGETS`), with a home and working directory inside it
/// so no user or project settings apply. Dropping it stops the daemon and
/// removes the directory.
pub struct FakeDevices {
    pub dir: PathBuf,
    pub fake: String,
    /// How long the fake targets take to show a change
    /// (`MOBIPILOT_FAKE_LATENCY_MS`), so tap spans are not near zero.
    pub latency_ms: u32,
    /// How long detaching a fake target takes (`MOBIPILOT_FAKE_STOP_MS`),
    /// as stopping the Android agent takes its time.
    pub stop_ms: u32,
    /// The longest quiet window a settle wait on a fake target uses
    /// (`MOBIPILOT_FAKE_QUIET_MS`); 0 leaves the wait's own 200 ms, as a
    /// benchmark measures it.
    pub quiet_ms: u32,
    pub program: PathBuf,
}

impl FakeDevices {
    /// Fake targets that show a change at once.
    pub fn new(program: PathBuf, fake: &str) -> Self {
        FakeDevices::slow(program, fake, 0)
    }

    /// Fake targets that show every change `latency_ms` late.
    pub fn slow(program: PathBuf, fake: &str, latency_ms: u32) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // The socket path must fit in 103 bytes.
        let base = std::env::temp_dir();
        let base = if base.as_os_str().len() > 60 {
            PathBuf::from("/tmp")
        } else {
            base
        };
        let dir = base.join(format!("mab-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        FakeDevices {
            dir,
            program,
            fake: fake.to_owned(),
            latency_ms,
            stop_ms: 0,
            quiet_ms: 0,
        }
    }

    /// These fake targets, each taking `stop_ms` to detach.
    pub fn stopping(mut self, stop_ms: u32) -> Self {
        self.stop_ms = stop_ms;
        self
    }

    /// These fake targets, their settle waits using a quiet window of at
    /// most `quiet_ms`: a fake screen has no animation to wait out, so a
    /// test that is not measuring the wait can shorten it.
    pub fn quiet(mut self, quiet_ms: u32) -> Self {
        self.quiet_ms = quiet_ms;
        self
    }

    /// The environment every command gets: the developer's `MOBIPILOT_*`
    /// variables and runtime directory removed, then this directory's own.
    pub fn env(&self) -> Vec<(OsString, Option<OsString>)> {
        let mut env: Vec<(OsString, Option<OsString>)> = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| {
                let key = key.to_string_lossy();
                key.starts_with("MOBIPILOT_") || key == "XDG_RUNTIME_DIR"
            })
            .map(|key| (key, None))
            .collect();
        let mut set = |key: &str, value: OsString| env.push((key.into(), Some(value)));
        set("HOME", self.dir.join("home").into());
        set("MOBIPILOT_SOCKET_DIR", self.dir.clone().into());
        set(
            "MOBIPILOT_DAEMON_BIN",
            self.program.with_file_name("mobipilot-daemon").into(),
        );
        set("MOBIPILOT_FAKE_TARGETS", self.fake.clone().into());
        set("MOBIPILOT_IDLE_TIMEOUT_MS", "60000".into());
        set(
            "MOBIPILOT_FAKE_LATENCY_MS",
            self.latency_ms.to_string().into(),
        );
        set("MOBIPILOT_FAKE_STOP_MS", self.stop_ms.to_string().into());
        set("MOBIPILOT_FAKE_QUIET_MS", self.quiet_ms.to_string().into());
        env
    }

    /// The CLI adapter's configuration for this directory, writing its files
    /// under `work_dir`.
    pub fn config(&self, work_dir: &Path) -> CliConfig {
        let mut config = CliConfig::new(work_dir);
        config.program = self.program.clone();
        config.env = self.env();
        config.cwd = Some(self.dir.clone());
        config.command_timeout = Duration::from_secs(60);
        config
    }

    /// `mobipilot --json <args>` in this directory's environment: its
    /// reply's `data`, asserting the command succeeded.
    pub fn cli(&self, args: &[&str]) -> Value {
        let mut command = Command::new(self.program.clone());
        for (key, value) in self.env() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        let output = command
            .arg("--json")
            .args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let reply: Value = serde_json::from_str(stdout.trim())
            .unwrap_or_else(|e| panic!("mobipilot {args:?} printed no JSON ({e}): {stdout}"));
        assert_eq!(reply["success"], true, "mobipilot {args:?}: {reply}");
        reply["data"].clone()
    }

    /// The pid of the daemon serving the directory, starting one if needed.
    pub fn daemon_pid(&self) -> u64 {
        self.cli(&["status"])["daemon"]["pid"].as_u64().unwrap()
    }
}

impl Drop for FakeDevices {
    fn drop(&mut self) {
        let mut command = Command::new(self.program.clone());
        for (key, value) in self.env() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        let _ = command
            .arg("shutdown")
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.dir);
    }
}
