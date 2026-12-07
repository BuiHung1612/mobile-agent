//! C2, a minimal eval runner (docs/research/eval-harness.md): a task is a
//! `mobipilot batch` plus state checks read back with `get text`, run on the
//! daemon's fake emulator. No LLM judge; a task passes only when every check
//! reads its expected value, whatever the batch reported.

mod common;

use std::process::{Command, Stdio};

use common::{FakeDevices, mobipilot};
use serde_json::Value;

const APP: &str = "dev.mobipilot.fixture.expo";
const DEVICE: &str = "emulator-5554";

struct Task {
    name: &'static str,
    /// Batch command strings, run in order; the step budget is their count.
    steps: &'static [&'static str],
    budget: usize,
    /// (element id, exact text it must show afterwards).
    checks: &'static [(&'static str, &'static str)],
}

#[derive(Debug)]
struct Outcome {
    passed: bool,
    steps_run: usize,
    steps_failed: usize,
}

/// Runs `task` on a fresh launch of the fake app: the batch, then each check.
fn run(devices: &FakeDevices, task: &Task) -> Outcome {
    let cli = |args: &[&str]| {
        let mut command = Command::new(mobipilot());
        for (key, value) in devices.env() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        let out = command
            .args(["--json", "--device", DEVICE, "--session", task.name])
            .args(args)
            .current_dir(&devices.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or(Value::Null)
    };
    // Setup: a clean launch (on a real emulator: `pm clear` then `am start`).
    cli(&["open", "--relaunch", "--", APP]);
    let reply = cli(&[&["batch"], task.steps].concat());
    let results = reply.as_array().cloned().unwrap_or_default();
    let steps_failed = results.iter().filter(|r| r["success"] != true).count();
    let passed = results.len() <= task.budget
        && task.checks.iter().all(|(id, want)| {
            let got = cli(&["get", "text", "--", &format!("id={id}")]);
            got["data"]["text"].as_str() == Some(want)
        });
    cli(&["close"]);
    Outcome {
        passed,
        steps_run: results.len(),
        steps_failed,
    }
}

const LOGIN: [&str; 3] = [
    "fill id=login-username agent",
    "fill id=login-password hunter2",
    "click id=login-submit",
];

const TASKS: &[Task] = &[
    Task {
        name: "login",
        steps: &LOGIN,
        budget: 3,
        checks: &[("login-status", "Welcome, agent")],
    },
    Task {
        name: "login-bad-password",
        steps: &[
            "fill id=login-username agent",
            "fill id=login-password nope",
            "click id=login-submit",
        ],
        budget: 3,
        checks: &[("login-status", "Invalid credentials")],
    },
    Task {
        name: "list-detail",
        steps: &["click id=tab-list", "click id=row-1"],
        budget: 2,
        checks: &[("detail-1", "Detail 1")],
    },
];

#[test]
fn the_example_tasks_pass_on_the_fake_emulator() {
    let devices = FakeDevices::new(&format!("android:{DEVICE}"));
    let outcomes: Vec<_> = TASKS.iter().map(|t| (t.name, run(&devices, t))).collect();
    let passed = outcomes.iter().filter(|(_, o)| o.passed).count();
    println!("success rate {passed}/{}", TASKS.len());
    for (name, o) in &outcomes {
        println!("{name}: {o:?}");
        assert!(o.passed, "{name} failed: {o:?}");
        assert_eq!(o.steps_failed, 0, "{name} wasted steps");
        assert!(o.steps_run > 0, "{name} ran no step");
    }
}

#[test]
fn a_check_that_does_not_hold_fails_the_task() {
    let devices = FakeDevices::new(&format!("android:{DEVICE}"));
    let task = Task {
        name: "neg",
        steps: &["click id=tab-list"],
        budget: 1,
        checks: &[("login-status", "Welcome, agent")],
    };
    assert!(!run(&devices, &task).passed);
}
