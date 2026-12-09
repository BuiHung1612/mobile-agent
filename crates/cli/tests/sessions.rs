//! Sessions (spec `agent-cli`: Sessions): claims and refs are isolated
//! between sessions, and a force flag takes a target over.

mod support;

use support::{APP, TestEnv};

#[test]
fn open_wait_flag_requires_a_foreground_app_and_stale_release_keeps_its_fresh_claim() {
    let env = TestEnv::start_with("android", &[("MOBIPILOT_FAKE_SPLASH_MS", "300")]);
    let failed = env
        .cli(&["--json", "open", APP, "--wait", "--timeout", "50"])
        .failed()
        .json();
    assert_eq!(failed["code"], "not_in_front", "{failed}");
    env.cli(&["open", APP, "--wait", "--timeout", "1500"]).ok();
    let fresh = env
        .cli(&["--json", "device", "release", "--stale"])
        .ok()
        .json();
    assert_eq!(fresh["data"]["released"], serde_json::json!([]), "{fresh}");
}

#[test]
fn linked_worktrees_have_distinct_default_claims_on_the_same_device() {
    let env = TestEnv::start("android");
    let root = env.path().join("repo");
    let linked = env.path().join("linked");
    std::fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-qm",
        "test",
    ]);
    git(&["worktree", "add", "--detach", linked.to_str().unwrap()]);
    let run = |cwd: &std::path::Path, args: &[&str]| {
        let output = env.command(args).current_dir(cwd).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let args = ["--json", "--device", "emulator-5554", "snapshot", "-i"];
    let first = run(&root, &args);
    assert_eq!(first["success"], true, "{first}");
    let second = run(&linked, &args);
    assert_eq!(second["code"], "target_claimed", "{second}");
    let holder = second["data"]["holder"].as_str().unwrap();
    assert!(holder.starts_with("worktree:"), "{second}");
    assert!(holder.ends_with(":device:emulator-5554"), "{second}");
    let subdir = root.join("nested");
    std::fs::create_dir(&subdir).unwrap();
    assert_eq!(run(&subdir, &args)["success"], true);
    let explicit = run(&linked, &["--json", "--session", holder, "snapshot"]);
    assert_eq!(explicit["success"], true, "{explicit}");
    let released = run(
        &root,
        &["--json", "--device", "emulator-5554", "device", "release"],
    );
    assert_eq!(
        released["data"]["released"],
        serde_json::json!(["emulator-5554"])
    );
    assert_eq!(run(&linked, &args)["success"], true);
}

#[test]
fn a_claimed_target_refuses_another_session_naming_the_holder_until_forced() {
    let env = TestEnv::start("android");
    env.cli(&["--session", "alice", "open", APP]).ok();
    let refused = env.cli(&["--session", "bob", "snapshot"]).failed();
    assert!(refused.stderr.contains("\"alice\""), "{}", refused.stderr);
    let reply = env
        .cli(&["--json", "--session", "bob", "snapshot"])
        .failed()
        .json();
    assert_eq!(reply["code"], "target_claimed", "{reply}");
    assert_eq!(reply["data"]["holder"], "alice");

    env.cli(&["--session", "bob", "--force", "snapshot"]).ok();
    let back = env
        .cli(&["--json", "--session", "alice", "snapshot"])
        .failed()
        .json();
    assert_eq!(back["data"]["holder"], "bob", "{back}");
}

#[test]
fn refs_are_isolated_between_sessions() {
    let env = TestEnv::start("android");
    env.cli(&["--session", "alice", "snapshot", "-i"]).ok();
    env.cli(&["--session", "alice", "close"]).ok();
    let refused = env
        .cli(&["--json", "--session", "bob", "click", "@e2"])
        .failed()
        .json();
    assert_eq!(refused["code"], "unknown_ref", "{refused}");
    assert!(
        refused["error"].as_str().unwrap_or("").contains("session"),
        "{refused}"
    );
    env.cli(&["--session", "bob", "snapshot", "-i"]).ok();
    env.cli(&["--session", "bob", "click", "@e2"]).ok();
}

#[test]
fn the_session_and_json_flags_have_environment_twins() {
    let env = TestEnv::start("android");
    let run = env
        .cli_env(
            &["open", APP],
            &[("MOBIPILOT_SESSION", "alice"), ("MOBIPILOT_JSON", "1")],
        )
        .ok();
    assert_eq!(run.json()["data"]["opened"], APP);
    let reply = env
        .cli_env(&["snapshot"], &[("MOBIPILOT_JSON", "true")])
        .failed()
        .json();
    assert_eq!(reply["data"]["holder"], "alice", "{reply}");
    let forced = env.cli_env(&["snapshot"], &[("MOBIPILOT_FORCE", "1")]).ok();
    assert!(forced.stdout.contains("login-submit"), "{}", forced.stdout);
}
