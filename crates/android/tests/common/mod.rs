//! Helpers shared by the integration tests, which run against a live device
//! only when [`SERIAL_VAR`] names one.
#![allow(dead_code)]

use std::sync::atomic::{AtomicU32, Ordering};

/// Environment variable naming the device the integration tests drive.
pub const SERIAL_VAR: &str = "MOBIPILOT_ANDROID_SERIAL";

/// The serial under test, or `None` after printing why `test` is skipped.
pub fn serial_or_skip(test: &str) -> Option<String> {
    match std::env::var(SERIAL_VAR) {
        Ok(serial) if !serial.trim().is_empty() => Some(serial.trim().to_owned()),
        _ => {
            eprintln!("skipped {test}: set {SERIAL_VAR} to a connected device's serial to run it");
            None
        }
    }
}

/// The variable that says whether this host holds the tests' wall-clock
/// bounds, the milliseconds measured on a quiet developer Mac: `off` on a
/// shared runner, whose load and coalesced timers they were not set for, as
/// `.github/workflows/device-tests.yml` sets it; unset or `on` elsewhere.
pub const HOST_GATES_VAR: &str = "MOBIPILOT_HOST_GATES";

/// Whether the tests judge their wall-clock bounds on this host.
pub fn host_gates() -> bool {
    match std::env::var(HOST_GATES_VAR).as_deref().map(str::trim) {
        Err(_) | Ok("" | "on") => true,
        Ok("off") => false,
        Ok(other) => panic!("{HOST_GATES_VAR} is on or off, not {other:?}"),
    }
}

/// Asserts that what `what` took is under `bound` where the host holds the
/// tests' wall-clock bounds; elsewhere prints it beside the bound.
#[track_caller]
pub fn under(what: &str, took: std::time::Duration, bound: std::time::Duration) {
    if host_gates() {
        assert!(took < bound, "{what} took {took:?}, not under {bound:?}");
    } else {
        eprintln!(
            "{what} took {took:?}; its bound, {bound:?}, is not judged here ({HOST_GATES_VAR}=off)"
        );
    }
}

/// A name no other test in any run on this host uses: a tag, the process id
/// and a counter. Safe as a file name and an abstract socket name.
pub fn unique_name(tag: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "mobipilot-it-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Nearest-rank percentile `p` (0 to 100) of samples; sorts them in place.
pub fn percentile(samples: &mut [f64], p: f64) -> f64 {
    assert!(!samples.is_empty(), "no samples");
    samples.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * samples.len() as f64).ceil() as usize;
    samples[rank.clamp(1, samples.len()) - 1]
}

/// Deterministic bytes that no transport compression shrinks (xorshift64*).
pub fn pattern(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        out.extend_from_slice(&state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(len);
    out
}

/// One test at a time drives the device's single UI automation role.
static DEVICE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Holds the device for the calling test; a test that panicked leaves
/// nothing to protect, so a poisoned lock is taken anyway.
pub fn device_lock() -> std::sync::MutexGuard<'static, ()> {
    DEVICE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The agent jar `agent-android/build.sh` wrote, or `$MOBIPILOT_JAR`.
pub fn agent_jar() -> android::agent::AgentJar {
    android::agent::AgentJar::locate().unwrap_or_else(|e| panic!("{e}"))
}

/// `classes.dex` of a jar `jar --create` wrote: found through the central
/// directory, since the local header of a deflated entry carries no sizes.
pub fn dex_of(jar: &[u8]) -> Vec<u8> {
    let u16_at = |at: usize| u16::from_le_bytes([jar[at], jar[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(jar[at..at + 4].try_into().unwrap()) as usize;
    let end = (0..=jar.len() - 22)
        .rev()
        .find(|&at| jar[at..at + 4] == *b"PK\x05\x06")
        .expect("an end of central directory");
    let mut entry = u32_at(end + 16);
    for _ in 0..u16_at(end + 10) {
        assert_eq!(
            &jar[entry..entry + 4],
            b"PK\x01\x02",
            "a central directory entry"
        );
        let name_len = u16_at(entry + 28);
        let name = &jar[entry + 46..entry + 46 + name_len];
        if name == b"classes.dex" {
            let method = u16_at(entry + 10);
            let size = u32_at(entry + 20);
            let local = u32_at(entry + 42);
            let data = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            let raw = &jar[data..data + size];
            return match method {
                0 => raw.to_vec(),
                8 => miniz_oxide::inflate::decompress_to_vec(raw).expect("inflate classes.dex"),
                other => panic!("compression method {other}"),
            };
        }
        entry += 46 + name_len + u16_at(entry + 30) + u16_at(entry + 32);
    }
    panic!("no classes.dex in the jar");
}

/// The current agent with every `mobipilot-android <current>` string
/// replaced by `version` (same length), as a bare dex, which `app_process`
/// loads like a jar. The dex checksum is recomputed, as ART verifies it.
pub fn agent_reporting(version: &str) -> android::agent::AgentJar {
    let current = format!("mobipilot-android {}", android::agent::AGENT_VERSION);
    let other = format!("mobipilot-android {version}");
    assert_eq!(
        current.len(),
        other.len(),
        "the version must keep its length"
    );
    let jar = agent_jar();
    let mut dex = dex_of(jar.bytes());
    let mut replaced = 0;
    let mut at = 0;
    while let Some(found) = dex[at..]
        .windows(current.len())
        .position(|w| w == current.as_bytes())
    {
        let start = at + found;
        dex[start..start + other.len()].copy_from_slice(other.as_bytes());
        replaced += 1;
        at = start + other.len();
    }
    assert!(replaced >= 2, "the banner and the hello name the version");
    let checksum = miniz_oxide::mz_adler32_oxide(1, &dex[12..]);
    dex[8..12].copy_from_slice(&checksum.to_le_bytes());
    android::agent::AgentJar::from_bytes(dex, version)
}

/// Kills, when dropped, the agents a test started that are still there,
/// by pid and only while `/proc/<pid>/cmdline` still names their socket.
pub struct Leftovers {
    device: android::adb::Device,
    agents: Vec<(u32, String)>,
}

impl Leftovers {
    pub fn new(device: &android::adb::Device) -> Leftovers {
        Leftovers {
            device: device.clone(),
            agents: Vec::new(),
        }
    }

    pub fn track(&mut self, pid: u32, socket: &str) {
        self.agents.push((pid, socket.to_owned()));
    }
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        for (pid, socket) in &self.agents {
            let _ = self.device.shell(&format!(
                "grep -q {socket} /proc/{pid}/cmdline 2>/dev/null && kill -9 {pid}"
            ));
        }
    }
}

/// Whether a process whose command line names `socket` runs.
pub fn agent_alive(device: &android::adb::Device, pid: u32, socket: &str) -> bool {
    device
        .shell(&format!("grep -q {socket} /proc/{pid}/cmdline"))
        .map(|out| out.success())
        .unwrap_or(false)
}

/// Waits, up to a minute, until no agent runs and nothing holds UI
/// automation, since the device is shared with other work whose agents or
/// `uiautomator dump` would otherwise turn into conflicts.
pub fn wait_until_quiet(device: &android::adb::Device) {
    let started = std::time::Instant::now();
    let mut reported = false;
    loop {
        let agents = device
            .shell(android::agent::PS_COMMAND)
            .map(|out| android::agent::parse_agents(&out.stdout_text()))
            .unwrap_or_default();
        let held = device
            .shell("dumpsys accessibility")
            .map(|out| out.stdout_text().contains("Ui Automation"))
            .unwrap_or(false);
        if agents.is_empty() && !held {
            return;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the device stayed busy for a minute: agents {agents:?}, UI automation held: {held}"
        );
        if !reported {
            eprintln!(
                "waiting for the shared device: agents {agents:?}, UI automation held: {held}"
            );
            reported = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Another user of the shared device changed what a test relies on: its
/// agent or `uiautomator` took UI automation, or it moved the app. The test
/// runs again once the device is quiet.
#[derive(Debug)]
pub struct Disturbed(pub String);

/// What another user of the device is doing: an agent that is not one of
/// `ours` runs, or something holds UI automation while none of ours runs.
pub fn others_on(device: &android::adb::Device, ours: &[u32]) -> Option<String> {
    let agents = device
        .shell(android::agent::PS_COMMAND)
        .map(|out| android::agent::parse_agents(&out.stdout_text()))
        .unwrap_or_default();
    let (mine, theirs): (Vec<_>, Vec<_>) = agents.into_iter().partition(|a| ours.contains(&a.pid));
    if !theirs.is_empty() {
        return Some(format!("another agent runs: {theirs:?}"));
    }
    let held = device
        .shell("dumpsys accessibility")
        .map(|out| out.stdout_text().contains("Ui Automation"))
        .unwrap_or(false);
    (held && mine.is_empty()).then(|| "another process holds UI automation".to_owned())
}

/// A deployment failure as a disturbance: a conflict with another holder,
/// or any failure while another user of the device runs an agent or holds
/// UI automation (another agent's `--force` kills ours). Anything else
/// fails the test.
pub fn disturbed_by(
    device: &android::adb::Device,
    error: android::agent::DeployError,
) -> Disturbed {
    match error {
        android::agent::DeployError::Conflict(conflict) => Disturbed(conflict.message()),
        other => match others_on(device, &[]) {
            Some(who) => Disturbed(format!("{other}, while {who}")),
            None => panic!("{other}"),
        },
    }
}

/// Runs `body` once the device is quiet, again after a disturbance, three
/// times at most.
pub fn retry_when_disturbed(
    test: &str,
    device: &android::adb::Device,
    mut body: impl FnMut() -> Result<(), Disturbed>,
) {
    const ATTEMPTS: u32 = 3;
    for attempt in 1..=ATTEMPTS {
        wait_until_quiet(device);
        match body() {
            Ok(()) => return,
            Err(Disturbed(why)) if attempt < ATTEMPTS => {
                eprintln!(
                    "{test}: attempt {attempt} disturbed by another user of the device ({why}); again"
                );
            }
            Err(Disturbed(why)) => panic!("{test}: disturbed {ATTEMPTS} times, last: {why}"),
        }
    }
}

/// The Compose fixture's package (`fixtures/compose`).
pub const COMPOSE: &str = "dev.mobipilot.fixture.compose";

/// The activity in front, as the activity manager names it.
pub fn foreground(device: &android::adb::Device) -> String {
    device
        .shell("dumpsys activity activities | grep -m1 topResumedActivity")
        .map(|out| out.stdout_text().trim().to_owned())
        .unwrap_or_default()
}

/// A disturbance unless the Compose fixture is in front.
pub fn compose_in_front(device: &android::adb::Device, what: &str) -> Result<(), Disturbed> {
    let front = foreground(device);
    if front.contains(COMPOSE) {
        Ok(())
    } else {
        Err(Disturbed(format!(
            "{what}: another app is in front ({front})"
        )))
    }
}

/// Starts the Compose fixture afresh on `tab`, waits until it is in front
/// and for the tree to settle.
pub fn launch_compose(device: &android::adb::Device, tab: &str) -> Result<(), Disturbed> {
    let out = device
        .shell(&format!(
            "am start -W -S -n {COMPOSE}/.MainActivity --es initial_tab {tab}"
        ))
        .unwrap();
    assert!(
        out.stdout_text().contains("Status: ok"),
        "the Compose fixture did not start: {}{}",
        out.stdout_text(),
        out.stderr_text()
    );
    let front = std::time::Instant::now();
    while compose_in_front(device, "launch").is_err() {
        if front.elapsed() > std::time::Duration::from_secs(5) {
            return compose_in_front(device, "launch");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_millis(800));
    Ok(())
}

/// Stops the Compose fixture when dropped.
pub struct Fixture(pub android::adb::Device);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.shell(&format!("am force-stop {COMPOSE}"));
    }
}
