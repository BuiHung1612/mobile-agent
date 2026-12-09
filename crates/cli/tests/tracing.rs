mod support;
use support::{APP, TestEnv};

#[test]
fn concurrent_trace_writers_append_complete_json_records() {
    let env = TestEnv::start("android");
    let path = env.path().join("parallel.jsonl");
    let mut children = Vec::new();
    for _ in 0..8 {
        children.push(
            env.command(&["--trace", path.to_str().unwrap(), "status"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
    }
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let text = std::fs::read_to_string(path).unwrap();
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records.len(), 8);
}

#[test]
fn tracing_appends_outcomes_but_never_input_values_or_screen_contents() {
    let env = TestEnv::start("android");
    env.cli(&["open", APP]).ok();
    let path = env.path().join("trace.jsonl");
    env.cli(&[
        "--trace",
        path.to_str().unwrap(),
        "fill",
        "#login-password",
        "NEVER_RECORD_THIS_SECRET",
    ])
    .ok();
    env.cli(&[
        "--trace",
        path.to_str().unwrap(),
        "--default-timeout",
        "1",
        "click",
        "#missing",
    ])
    .failed();
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("NEVER_RECORD_THIS_SECRET"));
    assert!(!text.contains("login-password"));
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        records
            .iter()
            .any(|r| r["command"] == "fill" && r["success"] == true)
    );
    assert!(
        records
            .iter()
            .any(|r| r["command"] == "click" && r["success"] == false)
    );
    assert!(
        records
            .iter()
            .all(|r| r["elapsed_ms"].as_f64().is_some_and(|ms| ms >= 0.0))
    );
}

#[test]
fn a_trace_record_carries_the_label_and_the_cli_wall_time() {
    let env = TestEnv::start("android");
    let path = env.path().join("label.jsonl");
    env.cli(&[
        "--trace",
        path.to_str().unwrap(),
        "--trace-label",
        "step-1.status",
        "status",
    ])
    .ok();
    let text = std::fs::read_to_string(path).unwrap();
    let record: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(record["label"], "step-1.status");
    assert!(record["process_ms"].as_f64().unwrap() >= record["elapsed_ms"].as_f64().unwrap());
    // A label that could carry text is refused before anything runs.
    env.cli(&["--trace-label", "has space", "status"]).failed();
}
