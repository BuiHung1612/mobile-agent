//! Scripted tasks checked against fake app state, independent of batch success.
use crate::process;
use std::process::Command;
use std::time::Duration;

use crate::fake_devices::FakeDevices;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Instant;

const APP: &str = "dev.mobipilot.fixture.expo";
const DEVICE: &str = "emulator-5554";

pub struct Task {
    pub name: &'static str,
    /// Batch command strings, run in order; the step budget is their count.
    pub steps: &'static [&'static str],
    pub budget: usize,
    /// (element id, exact text it must show afterwards).
    pub checks: &'static [(&'static str, &'static str)],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub name: String,
    pub elapsed_ms: f64,
    pub passed: bool,
    pub steps_run: usize,
    pub steps_failed: usize,
}

/// Runs `task` on a fresh launch of the fake app: the batch, then each check.
pub fn run(devices: &FakeDevices, task: &Task) -> Result<Outcome, String> {
    let started = Instant::now();
    let cli = |args: &[&str]| {
        let mut command = Command::new(&devices.program);
        for (key, value) in devices.env() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
            .args(["--json", "--device", DEVICE, "--session", task.name])
            .args(args)
            .current_dir(&devices.dir);
        let out = process::run(&mut command, Duration::from_secs(60))?;
        serde_json::from_str::<Value>(&out.stdout)
            .map_err(|e| format!("{}: invalid CLI reply: {e}", task.name))
    };
    // Setup must succeed; otherwise an old app state could pass a check.
    let opened = cli(&["open", "--relaunch", "--", APP])?;
    let reply = cli(&[&["batch"], task.steps].concat())?;
    let results = reply.as_array().cloned().unwrap_or_default();
    let steps_failed = results.iter().filter(|r| r["success"] != true).count();
    let mut passed = opened["success"] == true
        && results.len() == task.steps.len()
        && results.len() <= task.budget
        && !task.checks.is_empty();
    for (id, want) in task.checks {
        let got = cli(&["get", "text", "--", &format!("id={id}")])?;
        passed &= got["success"] == true && got["data"]["text"].as_str() == Some(want);
    }
    passed &= cli(&["close"])?["success"] == true;
    Ok(Outcome {
        name: task.name.into(),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        passed,
        steps_run: results.len(),
        steps_failed,
    })
}

const LOGIN: [&str; 3] = [
    "fill id=login-username agent",
    "fill id=login-password hunter2",
    "click id=login-submit",
];

pub const TASKS: &[Task] = &[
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
