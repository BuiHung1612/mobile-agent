//! C2, a minimal eval runner (docs/research/eval-harness.md): a task is a
//! `mobipilot batch` plus state checks read back with `get text`, run on the
//! daemon's fake emulator. No LLM judge; a task passes only when every check
//! reads its expected value, whatever the batch reported.

mod common;

use bench::tasks::{TASKS, Task, run};
use common::FakeDevices;
const DEVICE: &str = "emulator-5554";

#[test]
fn the_example_tasks_pass_on_the_fake_emulator() {
    let devices = FakeDevices::new(&format!("android:{DEVICE}"));
    let outcomes: Vec<_> = TASKS
        .iter()
        .map(|t| (t.name, run(&devices, t).unwrap()))
        .collect();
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
    assert!(!run(&devices, &task).unwrap().passed);
}
