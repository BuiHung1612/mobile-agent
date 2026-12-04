//! Idle exit (spec `agent-cli`: Daemon lifecycle): the daemon leaves after a
//! configurable period without requests, one hour by default, never with 0.

mod support;

use std::time::{Duration, Instant};

use serde_json::json;
use support::{Daemon, PID, SOCKET, VERSION};

#[test]
fn the_daemon_exits_after_its_idle_timeout_and_removes_its_files() {
    let started = Instant::now();
    let mut daemon = Daemon::builder()
        .fake("android")
        .env("MOBIPILOT_IDLE_TIMEOUT_MS", "400")
        .start();
    let status = daemon
        .wait_exit(Duration::from_secs(5))
        .expect("the daemon exits once idle");
    let lived = started.elapsed();
    assert!(status.success(), "idle exit is a clean exit: {status}");
    assert!(
        lived >= Duration::from_millis(400),
        "exited after {lived:?}"
    );
    for file in [SOCKET, PID, VERSION] {
        assert!(!daemon.dir.join(file).exists(), "{file} is left behind");
    }
}

/// Task 8.14: an idle daemon whose socket file was removed still exits,
/// and removes its directory with its lock.
#[test]
fn a_daemon_whose_socket_file_was_removed_still_exits_when_idle() {
    let dir = support::TempDir::new();
    let run = dir.path().join("run");
    let mut daemon = Daemon::builder()
        .fake("android")
        .socket_dir(&run)
        .env("MOBIPILOT_IDLE_TIMEOUT_MS", "400")
        .start();
    std::fs::remove_file(daemon.socket()).expect("the socket file can be removed");
    let status = daemon
        .wait_exit(Duration::from_secs(5))
        .expect("the daemon exits once idle, without its socket file");
    assert!(status.success(), "{status}");
    assert!(!run.exists(), "the daemon's directory is left behind");
}

/// The daemon outlives the process that started it. When that process read
/// the daemon's error output through a pipe, as a test or a benchmark does,
/// and dies, every write to the pipe fails; the daemon still exits once
/// idle, cleanly, and removes its files.
#[test]
fn a_daemon_whose_error_output_nobody_reads_still_exits_when_idle() {
    let started = Instant::now();
    let mut daemon = Daemon::builder()
        .fake("android")
        .env("MOBIPILOT_IDLE_TIMEOUT_MS", "400")
        .start();
    daemon.close_stderr();
    let status = daemon
        .wait_exit(Duration::from_secs(5))
        .expect("the daemon exits once idle, its error output unread");
    let lived = started.elapsed();
    assert!(status.success(), "idle exit is a clean exit: {status}");
    assert!(
        lived >= Duration::from_millis(400),
        "exited after {lived:?}"
    );
    for file in [SOCKET, PID, VERSION] {
        assert!(!daemon.dir.join(file).exists(), "{file} is left behind");
    }
}

#[test]
fn requests_postpone_the_idle_exit() {
    let mut daemon = Daemon::builder()
        .fake("android")
        .env("MOBIPILOT_IDLE_TIMEOUT_MS", "600")
        .start();
    let busy_until = Instant::now() + Duration::from_millis(1500);
    let mut last = Instant::now();
    while Instant::now() < busy_until {
        let status = daemon.request(json!({"action": "status"}));
        assert_eq!(status["success"], true, "{status}");
        last = Instant::now();
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(
        daemon.is_running(),
        "requests every 150 ms keep the daemon up"
    );
    daemon
        .wait_exit(Duration::from_secs(5))
        .expect("the daemon exits once the requests stop");
    let quiet = last.elapsed();
    assert!(
        quiet >= Duration::from_millis(600),
        "exited {quiet:?} after the last request"
    );
}

#[test]
fn an_idle_timeout_of_zero_disables_the_exit() {
    let mut daemon = Daemon::builder()
        .fake("android")
        .env("MOBIPILOT_IDLE_TIMEOUT_MS", "0")
        .start();
    std::thread::sleep(Duration::from_millis(1200));
    assert!(daemon.is_running());
    let status = daemon.request(json!({"action": "status"}));
    assert_eq!(
        status["data"]["daemon"]["idleTimeoutMs"],
        json!(null),
        "{status}"
    );
}

#[test]
fn the_idle_timeout_defaults_to_one_hour() {
    let daemon = Daemon::builder()
        .fake("android")
        .without_env("MOBIPILOT_IDLE_TIMEOUT_MS")
        .start();
    let status = daemon.request(json!({"action": "status"}));
    assert_eq!(
        status["data"]["daemon"]["idleTimeoutMs"], 3_600_000,
        "{status}"
    );
}

#[test]
fn idle_timeouts_take_the_units_agent_browser_takes() {
    for (given, ms) in [
        ("2500", 2500),
        ("3s", 3000),
        ("2m", 120_000),
        ("1h", 3_600_000),
    ] {
        let daemon = Daemon::builder()
            .fake("android")
            .arg("--idle-timeout")
            .arg(given)
            .start();
        let status = daemon.request(json!({"action": "status"}));
        assert_eq!(
            status["data"]["daemon"]["idleTimeoutMs"], ms,
            "{given}: {status}"
        );
    }
}
