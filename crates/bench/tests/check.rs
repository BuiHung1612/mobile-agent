//! Invalid baselines must fail before starting a daemon or a benchmark build.
use std::process::Command;

#[test]
fn baseline_options_cannot_be_silently_ignored_by_subcommands() {
    let out = Command::new(env!("CARGO_BIN_EXE_mobipilot-bench"))
        .args(["--output", "unused-c2.json", "default-gates"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn empty_baseline_is_refused_before_running_the_suite() {
    let path = std::env::temp_dir().join(format!("c2-empty-{}.json", std::process::id()));
    std::fs::write(
        &path,
        serde_json::json!({
            "schema_version": 1, "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH, "tasks": [], "metrics": {}
        })
        .to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mobipilot-bench"))
        .arg("--compare")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("empty baseline"));
}
