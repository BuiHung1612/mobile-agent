//! `--record FILE` writes the actions that succeeded as a batch file with
//! stable selectors and placeholders for secrets; `batch --file` replays it.

mod support;

use serde_json::Value;
use support::{APP, TestEnv, ref_of};

fn read(path: &std::path::Path) -> (String, Value) {
    let text = std::fs::read_to_string(path).unwrap();
    let json = serde_json::from_str(&text).unwrap();
    (text, json)
}

/// Records a login on the fixture's login screen, refs and all.
fn record_login(env: &TestEnv, file: &str, password_flags: &[&str]) {
    env.cli(&["--record", file, "open", APP]).ok();
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let user = ref_of(&listing, "login-username");
    let pass = ref_of(&listing, "login-password");
    let submit = ref_of(&listing, "login-submit");
    env.cli(&["--record", file, "fill", &user, "agent"]).ok();
    let mut fill = vec!["--record", file, "fill", &pass, "hunter2"];
    fill.extend(password_flags);
    env.cli(&fill).ok();
    env.cli(&[
        "--record",
        file,
        "click",
        &submit,
        "--expect",
        "Welcome, agent",
    ])
    .ok();
}

#[test]
fn a_recording_replays_on_a_fresh_target_with_the_secret_from_the_environment() {
    let env = TestEnv::start("android");
    let file = env.path().join("login.json");
    let path = file.to_str().unwrap();
    record_login(&env, path, &["--record-as", "PASSWORD"]);
    let (text, json) = read(&file);
    assert!(
        !text.contains("hunter2"),
        "the secret reached the file: {text}"
    );
    assert_eq!(json["secrets"], serde_json::json!(["PASSWORD"]));
    assert_eq!(
        json["steps"],
        serde_json::json!([
            ["open", APP],
            ["fill", "#login-username", "agent"],
            ["fill", "#login-password", "${PASSWORD}"],
            ["click", "#login-submit", "--expect=Welcome, agent"],
        ]),
        "{text}"
    );

    let fresh = TestEnv::start("android");
    // Without the secret nothing runs.
    let missing = fresh.cli(&["batch", "--file", path]).failed();
    assert!(missing.stderr.contains("PASSWORD"), "{}", missing.stderr);
    let run = fresh
        .cli_env(
            &["--json", "batch", "--file", path],
            &[("PASSWORD", "hunter2")],
        )
        .ok();
    assert!(!run.stdout.contains("hunter2"), "{}", run.stdout);
    let human = fresh
        .cli_env(&["batch", "--file", path], &[("PASSWORD", "hunter2")])
        .ok();
    assert!(!human.stdout.contains("hunter2"), "{}", human.stdout);
    assert!(
        run.json()
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["success"] == true)
    );
    fresh.cli(&["wait", "--text", "Welcome, agent"]).ok();
}

#[test]
fn replaying_a_recording_while_recording_keeps_the_secret_out_of_the_new_file() {
    let env = TestEnv::start("android");
    let file = env.path().join("login.json");
    record_login(&env, file.to_str().unwrap(), &["--record-as", "PASSWORD"]);

    let fresh = TestEnv::start("android");
    let again = fresh.path().join("again.json");
    fresh
        .cli_env(
            &[
                "--record",
                again.to_str().unwrap(),
                "batch",
                "--file",
                file.to_str().unwrap(),
            ],
            &[("PASSWORD", "hunter2")],
        )
        .ok();
    let (text, _) = read(&again);
    assert!(
        !text.contains("hunter2"),
        "the secret reached the file: {text}"
    );
}

#[test]
fn replaying_into_a_plainly_named_field_while_recording_keeps_the_secret_out() {
    let env = TestEnv::start("android");
    let file = env.path().join("in.json");
    let steps = serde_json::json!({
        "mobipilot_recording": 1,
        "secrets": ["LICENSE_A"],
        "steps": [["open", APP], ["fill", "#login-username", "${LICENSE_A}"]],
    });
    std::fs::write(&file, steps.to_string()).unwrap();
    let again = env.path().join("again.json");
    env.cli_env(
        &[
            "--record",
            again.to_str().unwrap(),
            "batch",
            "--file",
            file.to_str().unwrap(),
        ],
        &[("LICENSE_A", "zq8817")],
    )
    .ok();
    let (text, _) = read(&again);
    assert!(
        !text.contains("zq8817"),
        "the secret reached the file: {text}"
    );
}

#[test]
fn a_masked_field_is_never_recorded_as_text() {
    let env = TestEnv::start("android");
    let file = env.path().join("login.json");
    record_login(&env, file.to_str().unwrap(), &[]);
    let (text, json) = read(&file);
    assert!(!text.contains("hunter2"), "{text}");
    assert_eq!(
        json["steps"][2],
        serde_json::json!(["fill", "#login-password", "${SECRET_3}"])
    );
    assert_eq!(json["secrets"], serde_json::json!(["SECRET_3"]));
    assert!(
        json["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("masked")
    );
}

#[test]
fn failed_actions_and_reads_are_not_recorded() {
    let env = TestEnv::start("android");
    let file = env.path().join("r.json");
    let path = file.to_str().unwrap();
    env.cli(&["--record", path, "open", APP]).ok();
    env.cli(&["--record", path, "snapshot", "-i"]).ok();
    env.cli(&[
        "--record",
        path,
        "click",
        "#nothing-here",
        "--timeout",
        "200",
    ])
    .failed();
    env.cli(&[
        "--record",
        path,
        "fill",
        "#login-username",
        "x",
        "--expect",
        "never shown",
        "--timeout",
        "200",
    ])
    .failed();
    env.cli(&["--record", path, "press", "Back"]).ok();
    let (_, json) = read(&file);
    assert_eq!(
        json["steps"],
        serde_json::json!([["open", APP], ["press", "Back"]])
    );
}

#[test]
fn a_click_records_the_text_the_screen_showed_after_it() {
    let env = TestEnv::start("android");
    let file = env.path().join("r.json");
    let path = file.to_str().unwrap();
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let fixture = ref_of(&listing, "launcher-fixture");
    env.cli_env(
        &["--record", path, "click", &fixture],
        &[("MOBIPILOT_NO_DELTA", "0")],
    )
    .ok();
    let (text, json) = read(&file);
    let step = json["steps"][0].as_array().unwrap();
    assert_eq!(step[1], "#launcher-fixture", "{text}");
    assert!(step[2].as_str().unwrap().starts_with("--expect="), "{text}");
}

#[test]
fn recording_into_a_file_that_is_no_recording_leaves_it_alone() {
    let env = TestEnv::start("android");
    let file = env.path().join("other.json");
    std::fs::write(&file, "[[\"wait\",\"1\"]]").unwrap();
    let run = env
        .cli(&["--record", file.to_str().unwrap(), "open", APP])
        .ok();
    assert!(
        run.stderr.contains("not a mobipilot recording"),
        "{}",
        run.stderr
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[[\"wait\",\"1\"]]"
    );
}

#[test]
fn text_into_an_unidentified_field_is_never_recorded_as_text() {
    let env = TestEnv::start("android");
    let file = env.path().join("r.json");
    let path = file.to_str().unwrap();
    env.cli(&["open", APP]).ok();
    // The focused field, no target.
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    env.cli(&["click", &ref_of(&listing, "login-password")])
        .ok();
    env.cli(&["--record", path, "type", "hunter2"]).ok();
    // A selector the name of which does not look secret.
    env.cli(&[
        "--record",
        path,
        "fill",
        "role=textbox text=Password",
        "hunter3",
    ])
    .ok();
    let (text, json) = read(&file);
    assert!(!text.contains("hunter"), "{text}");
    assert_eq!(json["steps"][0], serde_json::json!(["type", "${SECRET_1}"]));
    assert_eq!(json["secrets"][0], "SECRET_1");
}

#[test]
fn open_env_and_links_that_may_hold_tokens_are_not_recorded() {
    let env = TestEnv::start("android");
    let file = env.path().join("r.json");
    let path = file.to_str().unwrap();
    let opened = env
        .cli(&["--record", path, "open", APP, "--env", "TOKEN=s3cret"])
        .ok();
    assert!(opened.stderr.contains("not recorded"), "{}", opened.stderr);
    let linked = env.cli(&[
        "--record",
        path,
        "link",
        "myapp://cb?token=s3cret",
        "--app",
        APP,
    ]);
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap_or_default()
            .contains("s3cret")
    );
    // A link the fixture refuses is no step either; one it takes says why.
    assert!(
        !linked.success() || linked.stderr.contains("not recorded"),
        "{}",
        linked.stderr
    );
}

#[test]
fn replay_fills_in_only_declared_secrets_once_and_only_in_entered_text() {
    let env = TestEnv::start("android");
    let file = env.path().join("poisoned.json");
    let steps = serde_json::json!({
        "mobipilot_recording": 1,
        "secrets": ["TOKEN_A"],
        "steps": [
            ["open", APP],
            ["fill", "#login-username", "${TOKEN_A}|${TOKEN_B}"],
            ["click", "text=${TOKEN_A}", "--timeout", "200"],
        ],
    });
    std::fs::write(&file, steps.to_string()).unwrap();
    env.cli_env(
        &["batch", "--file", file.to_str().unwrap()],
        &[("TOKEN_A", "x${TOKEN_B}"), ("TOKEN_B", "boom")],
    )
    .failed();
    let held = env.cli(&["get", "value", "#login-username"]).ok().stdout;
    assert!(held.contains("x${TOKEN_B}|${TOKEN_B}"), "{held}");
    assert!(!held.contains("boom"), "{held}");
}

#[test]
fn recording_a_ref_leaves_the_sessions_snapshot_baseline_alone() {
    let env = TestEnv::start("android");
    let file = env.path().join("r.json");
    env.cli(&["open", APP]).ok();
    let listing = env.cli(&["snapshot", "-i"]).ok().stdout;
    let user = ref_of(&listing, "login-username");
    env.cli(&["--record", file.to_str().unwrap(), "fill", &user, "agent"])
        .ok();
    // The diff is against the whole screen listed before, not the one
    // element the probe read.
    env.cli(&["keyboard", "hide"]).ok();
    env.cli(&["click", "#tab-list"]).ok();
    let diff = env.cli(&["--json", "diff", "snapshot"]).ok().json();
    let removed = diff["data"]["removed"].to_string();
    assert!(removed.contains("login-submit"), "{diff}");
}

#[test]
fn a_recording_notes_the_session_and_leaves_no_temporary_file() {
    let env = TestEnv::start("android");
    let dir = env.path().join("rec");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("r.json");
    env.cli(&[
        "--session",
        "mine",
        "--record",
        file.to_str().unwrap(),
        "open",
        APP,
    ])
    .ok();
    assert_eq!(read(&file).1["session"], "mine");
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["r.json"]);
}
