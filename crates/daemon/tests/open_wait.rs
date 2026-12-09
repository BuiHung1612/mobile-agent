mod support;
use serde_json::json;
use std::time::{Duration, Instant};
use support::{APP, Daemon};

#[test]
fn open_wait_requires_the_foreground_tree_within_its_timeout() {
    let daemon = Daemon::builder()
        .fake("android")
        .env("MOBIPILOT_FAKE_SPLASH_MS", "300")
        .start();
    let started = Instant::now();
    let failed = daemon.request(json!({"action":"open", "app":APP, "wait":true, "timeout":50}));
    assert_eq!(failed["success"], false, "{failed}");
    assert_eq!(failed["code"], "not_in_front", "{failed}");
    assert!(started.elapsed() < Duration::from_secs(1));
    let opened = daemon.request(json!({"action":"open", "app":APP, "wait":true, "timeout":1500}));
    assert_eq!(opened["success"], true, "{opened}");
    let screen = daemon.request(json!({"action":"snapshot", "interactive":true}));
    assert_eq!(screen["data"]["origin"], APP, "{screen}");
    assert!(
        screen["data"]["snapshot"]
            .as_str()
            .unwrap()
            .contains("login-submit"),
        "{screen}"
    );
}
