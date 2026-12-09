//! `scenario --ab` against stub scripts: no device, no mobipilot.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bench::scenario::{self, Config, Scenario, Side};

/// A stub that logs `SOCKET_DIR argv` to `log`, says `open --help` has
/// `help_flag`, fails `status` when `fail_status`, and takes `delay` seconds
/// over `scroll`.
fn stub(
    dir: &Path,
    name: &str,
    log: &Path,
    help_flag: &str,
    fail_status: bool,
    delay: &str,
) -> PathBuf {
    let path = dir.join(name);
    let body = format!(
        "#!/bin/sh\n\
         echo \"$MOBIPILOT_SOCKET_DIR $*\" >> {log}\n\
         case \"$1\" in\n\
           open) if [ \"$2\" = --help ]; then echo 'Usage: open {help_flag}'; exit 0; fi ;;\n\
           status) {status} ;;\n\
           scroll) sleep {delay} ;;\n\
         esac\n\
         exit 0\n",
        log = log.display(),
        status = if fail_status { "exit 3" } else { ":" },
    );
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

const SCENARIO: &str = r#"{
  "name": "stub",
  "steps": [
    { "name": "open", "argv": ["open", "${APP}", "--wait"], "needs": "open --wait", "old": null },
    { "name": "open_compat", "argv": ["open", "${APP}", "--wait"], "needs": "open --wait",
      "old": ["open", "${APP}"] },
    { "name": "needs_only", "argv": ["open", "${APP}", "--wait"], "needs": "open --wait" },
    { "name": "scroll", "argv": ["scroll", "down"] },
    { "name": "status", "argv": ["status"] }
  ]
}"#;

fn config(dir: &Path, old: PathBuf, new: PathBuf, runs: u32) -> Config {
    Config {
        old,
        new,
        runs,
        vars: BTreeMap::from([("APP".to_owned(), "com.example".to_owned())]),
        step_timeout: Duration::from_secs(20),
        socket_root: dir.to_path_buf(),
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mp-scn-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn runs_interleaved_with_private_sockets_and_reports_both_sides() {
    let dir = temp("ab");
    let log = dir.join("calls.log");
    let old = stub(&dir, "old", &log, "[--timeout]", true, "0");
    let new = stub(&dir, "new", &log, "[--wait]", false, "0.05");
    let scenario = Scenario::from_json(SCENARIO).unwrap();
    let samples = scenario::run(&scenario, &config(&dir, old, new, 3)).unwrap();

    // Interleaved: the first scroll call of each run alternates the sockets.
    let calls = fs::read_to_string(&log).unwrap();
    let scrolls: Vec<&str> = calls
        .lines()
        .filter(|l| l.ends_with("scroll down"))
        .map(|l| l.split(' ').next().unwrap().rsplit('/').next().unwrap())
        .collect();
    assert_eq!(
        scrolls,
        [
            "mp-ab-old",
            "mp-ab-new",
            "mp-ab-old",
            "mp-ab-new",
            "mp-ab-old",
            "mp-ab-new"
        ]
    );

    // `open` needs --wait: old lacks it (skipped, with the note), new runs it.
    let old_open = scenario::step_stats(&samples, Side::Old, "open");
    assert_eq!((old_open.skipped, old_open.n), (3, 0));
    assert_eq!(scenario::step_stats(&samples, Side::New, "open").n, 3);
    // `open_compat` runs old's own variant, without --wait.
    assert!(
        calls
            .lines()
            .any(|l| l.contains("mp-ab-old open com.example") && !l.ends_with("--wait"))
    );
    assert_eq!(
        scenario::step_stats(&samples, Side::Old, "open_compat").n,
        3
    );
    // Failures count and are left out of the timings.
    let old_status = scenario::step_stats(&samples, Side::Old, "status");
    assert_eq!((old_status.failures, old_status.n), (3, 0));
    assert_eq!(
        scenario::step_stats(&samples, Side::New, "status").failures,
        0
    );
    let new_scroll = scenario::step_stats(&samples, Side::New, "scroll")
        .timing
        .unwrap();
    assert!(
        new_scroll.min >= 50.0
            && new_scroll.min <= new_scroll.median
            && new_scroll.median <= new_scroll.max
    );

    let table = scenario::table(&scenario, &samples, 3);
    println!("{table}");
    assert!(table.contains("skipped"));
    assert!(table.contains("old binary does not support `open --wait`"));
    let csv = scenario::csv(&samples);
    assert!(csv.starts_with("side,run,step,rc,ms\n"));
    assert!(csv.contains("old,1,open,skipped,0"));
    assert!(csv.contains("old,1,status,3,"));
    let json = scenario::json(&scenario, &samples, 3);
    let ids: Vec<&str> = json["benchmarks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"scenario/stub/new/scroll"));
    assert!(!ids.contains(&"scenario/stub/old/status"));
    let scroll = &json["benchmarks"][ids
        .iter()
        .position(|i| *i == "scenario/stub/new/scroll")
        .unwrap()];
    for key in ["median_ns", "p95_ns", "samples", "failures"] {
        assert!(scroll[key].is_number(), "{key}");
    }
    assert!(json["metrics"]["scenario/stub/new/scroll/median_ns"].is_number());
    assert!(scroll["spread_ns"]["low"].is_number() && scroll["allocations"].is_null());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_variable_fails_before_anything_runs() {
    let dir = temp("var");
    let log = dir.join("calls.log");
    let old = stub(&dir, "old", &log, "", false, "0");
    let scenario = Scenario::from_json(SCENARIO).unwrap();
    let mut config = config(&dir, old.clone(), old, 1);
    config.vars.clear();
    let error = scenario::run(&scenario, &config).unwrap_err();
    assert!(error.contains("--var APP=VALUE"), "{error}");
    assert!(!log.exists() || !fs::read_to_string(&log).unwrap().contains("scroll"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_scenario_needs_an_argv_for_each_side() {
    assert!(Scenario::from_json(r#"{"steps":[{"name":"x","old":["a"]}]}"#).is_err());
    assert!(Scenario::from_json(r#"{"steps":[{"name":"x","old":["a"],"new":["b"]}]}"#).is_ok());
    assert!(Scenario::from_json(r#"{"steps":[]}"#).is_err());
    let sample = include_str!("../scenarios/sample.json");
    assert!(Scenario::from_json(sample).is_ok());
}
