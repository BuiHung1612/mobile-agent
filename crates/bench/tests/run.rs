//! Task 9.6: `mobipilot-bench run --target <id>` measures `mobipilot`
//! through the CLI adapter against a daemon, on the fixtures of each target's
//! platform: the golden checks first, then the timed series, with the
//! baselines by default, into both reports. The tests run it on the daemon's
//! fake targets, with fake baseline tools, or none, on a `PATH` of their own.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bench::adapter::Role;
use bench::fixture::Fixture;
use bench::flow;
use bench::gates::GateSet;
use bench::harness::Subject;
use bench::plan;
use bench::provenance::ToolStatus;
use bench::report::Report;
use bench::target::{Platform, Target, TargetClass};
use common::FakeDevices;
use common::tools::{Tools, end_screen};
use serde_json::{Value, json};

/// `PATH` holding `bin` and the system directories the harness's probes need,
/// and none of the places a real tool is installed.
fn hermetic_path(bin: &Path) -> String {
    format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", bin.display())
}

/// A gate file no fake run misses: every default gate with a limit at a
/// minute.
fn relaxed_gates(dir: &Path) -> PathBuf {
    let mut gates = GateSet::defaults();
    for gate in &mut gates.gates {
        gate.limit_ms = gate.limit_ms.map(|_| 60_000.0);
    }
    let path = dir.join("gates.json");
    fs::write(&path, gates.to_json()).unwrap();
    path
}

/// `mobipilot-bench run <args>` in `devices`' environment, whose daemon
/// serves its fake targets, with `path` as `PATH`.
fn bench_run(devices: &FakeDevices, path: &str, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mobipilot-bench"));
    for (key, value) in devices.env() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command
        .env("PATH", path)
        .arg("run")
        .args(args)
        .current_dir(&devices.dir)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The report `run` wrote into `out`, checking that the markdown agrees with
/// the JSON on every number.
fn written(out: &Path) -> Report {
    let json = fs::read_to_string(out.join("report.json")).unwrap();
    let md = fs::read_to_string(out.join("report.md")).unwrap();
    let value: Value = serde_json::from_str(&json).unwrap();
    common::assert_every_markdown_number_is_in_the_json(&md, &value);
    Report::from_json(&json).unwrap()
}

/// Asserts that `report` measured mobipilot on `target` with `fixtures`,
/// every series the plan lists, and read each flow's golden before timing it.
fn assert_measured_as_planned(report: &Report, target: &Target, fixtures: &[Fixture]) {
    let under_test: Vec<_> = report
        .measurements
        .iter()
        .filter(|m| m.tool == "mobipilot")
        .collect();
    let measured: Vec<(Option<Fixture>, String)> = under_test
        .iter()
        .map(|m| (m.fixture, m.subject.to_string()))
        .collect();
    let planned: Vec<(Option<Fixture>, String)> = plan::series(target, fixtures)
        .iter()
        .map(|s| (s.fixture, s.subject.to_string()))
        .collect();
    assert_eq!(measured, planned);
    for m in under_test {
        assert_eq!(m.target, target.id);
        assert_eq!(m.error, None, "{} on {:?}", m.subject, m.fixture);
        assert_eq!(m.not_measured, None, "{} on {:?}", m.subject, m.fixture);
        assert_eq!(
            m.stats.map(|s| s.n),
            Some(1),
            "{} on {:?}: {:?}",
            m.subject,
            m.fixture,
            m.samples
        );
        if let Subject::Flow(name) = &m.subject {
            let golden = flow::reference(Fixture::Expo)
                .into_iter()
                .find(|f| f.name == *name)
                .unwrap()
                .golden;
            assert_eq!(m.end_state.as_ref(), Some(&golden), "{name}");
        }
    }
}

#[test]
fn a_run_measures_mobipilot_on_a_fake_emulator_and_the_baselines_beside_it() {
    let devices = FakeDevices::new("android:emulator-5590");
    let tools = Tools::new("run-emulator", Platform::Android, end_screen);
    let out = tools.dir.join("report");
    let cli = common::mobipilot();
    let gates = relaxed_gates(&tools.dir);
    let output = bench_run(
        &devices,
        &hermetic_path(&tools.bin),
        &[
            "--target",
            "emulator-5590",
            "--fixture",
            "expo",
            "--tool",
            "mobipilot",
            "--cli",
            cli.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--warmup",
            "0",
            "--retries",
            "0",
            "--gates",
            gates.to_str().unwrap(),
        ],
    );
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains(&format!(
            "wrote {} and {}",
            out.join("report.json").display(),
            out.join("report.md").display()
        )),
        "{stdout}"
    );
    assert!(stdout.contains("gate checks passed"), "{stdout}");
    let report = written(&out);

    // The fake emulator gives frames; its driver reports no controller.
    let target: Target = serde_json::from_value(json!({
        "id": "emulator-5590", "class": "android-emulator", "model": "fake",
        "os": "Android 16", "api_level": null, "controller": null, "frame_source": true
    }))
    .unwrap();
    assert_eq!(report.provenance.targets, std::slice::from_ref(&target));
    let tool = |name: &str| {
        report
            .provenance
            .tools
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no tool {name}"))
    };
    let mobipilot = tool("mobipilot");
    assert_eq!(
        (mobipilot.role, mobipilot.status, mobipilot.version.clone()),
        (
            Role::UnderTest,
            ToolStatus::Available,
            Some(common::mobipilot_version())
        )
    );
    assert_measured_as_planned(&report, &target, &[Fixture::Expo]);

    // The baselines run the same flows by default, each checked against its
    // golden before any of them is timed.
    for (name, big_nodes) in [
        ("maestro", 509),
        ("maestro-runner", 508),
        ("agent-device", 509),
    ] {
        assert_eq!(tool(name).status, ToolStatus::Available, "{name}");
        let flows: Vec<_> = report
            .measurements
            .iter()
            .filter(|m| m.tool == name)
            .collect();
        assert_eq!(flows.len(), 3, "{name}");
        for m in flows {
            let Subject::Flow(flow) = &m.subject else {
                panic!("{name} measured {}", m.subject)
            };
            assert!(m.end_state.is_some(), "{name} {flow}");
            assert_eq!(m.error, None, "{name} {flow}");
            assert_eq!(m.stats.map(|s| s.n), Some(1), "{name} {flow}");
            let nodes = (flow == "big-screen").then_some((big_nodes, big_nodes));
            assert_eq!(m.nodes.map(|n| (n.min, n.max)), nodes, "{name} {flow}");
        }
        let log = tools.log(name);
        assert_eq!(
            log[..6],
            [
                "run login",
                "read",
                "run list-scroll",
                "read",
                "run big-screen",
                "read"
            ],
            "{name}: {log:?}"
        );
    }
}

#[test]
fn a_run_on_a_fake_simulator_runs_swiftui_and_expo_through_the_cli_beside_the_bench() {
    let devices = FakeDevices::new("ios:FAKE-IOS-9");
    let dir = common::scratch("run-simulator");
    // No mobipilot and no baseline on PATH: the run drives the
    // mobipilot built beside mobipilot-bench, and skips the baselines.
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    common::mobipilot();
    let out = dir.join("report");
    let gates = relaxed_gates(&dir);
    let output = bench_run(
        &devices,
        &hermetic_path(&bin),
        &[
            "--target",
            "FAKE-IOS-9",
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--warmup",
            "0",
            "--retries",
            "0",
            "--gates",
            gates.to_str().unwrap(),
        ],
    );
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let report = written(&out);
    let target: Target = serde_json::from_value(json!({
        "id": "FAKE-IOS-9", "class": "simulator", "model": "fake", "os": "iOS 26.5",
        "api_level": null, "controller": null, "frame_source": true
    }))
    .unwrap();
    assert_eq!(report.provenance.targets, std::slice::from_ref(&target));
    assert_measured_as_planned(&report, &target, &[Fixture::SwiftUi, Fixture::Expo]);
    for name in ["maestro", "maestro-runner", "agent-device"] {
        let tool = report
            .provenance
            .tools
            .iter()
            .find(|t| t.name == name)
            .unwrap();
        assert_eq!(tool.status, ToolStatus::Skipped, "{name}");
    }
    assert!(report.measurements.iter().all(|m| m.tool == "mobipilot"));
}

/// `--flow` measures one reference flow again without the rest of a run: only
/// the named flow, on each of the target's fixtures, after its golden check,
/// and no primitive. A name that is no reference flow is refused, as is
/// `--flow` with a fake script, whose series make up its run.
#[test]
fn a_run_with_flow_times_only_that_flow_on_each_fixture() {
    let devices = FakeDevices::new("ios:FAKE-IOS-9");
    let dir = common::scratch("run-one-flow");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cli = common::mobipilot();
    let out = dir.join("report");
    let output = bench_run(
        &devices,
        &hermetic_path(&bin),
        &[
            "--target",
            "FAKE-IOS-9",
            "--flow",
            "list-scroll",
            "--cli",
            cli.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--warmup",
            "0",
            "--retries",
            "0",
        ],
    );
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let report = written(&out);
    let measured: Vec<(&str, Option<Fixture>, String)> = report
        .measurements
        .iter()
        .map(|m| (m.tool.as_str(), m.fixture, m.subject.to_string()))
        .collect();
    let list = |fixture| ("mobipilot", Some(fixture), "flow list-scroll".to_owned());
    assert_eq!(measured, [list(Fixture::SwiftUi), list(Fixture::Expo)]);
    let golden = flow::list_scroll(Fixture::Expo).golden;
    for m in &report.measurements {
        assert_eq!(m.error, None, "{:?}", m.fixture);
        assert_eq!(
            m.stats.map(|s| s.n),
            Some(1),
            "{:?}: {:?}",
            m.fixture,
            m.samples
        );
        assert_eq!(m.end_state.as_ref(), Some(&golden), "{:?}", m.fixture);
    }

    let (code, stderr) = refused(&devices, &["--target", "FAKE-IOS-9", "--flow", "checkout"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("invalid value 'checkout'"), "{stderr}");
    let (code, stderr) = refused(&devices, &["--fake", "script.json", "--flow", "login"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("cannot be used with"), "{stderr}");
}

/// Task 10.26: `--primitive` measures a primitive again on each target's
/// fixtures, alone or beside the flows `--flow` names, without the rest of
/// the plan.
#[test]
fn a_run_with_primitive_measures_only_that_primitive_beside_the_named_flows() {
    let devices = FakeDevices::new("ios:FAKE-IOS-9");
    let dir = common::scratch("run-one-primitive");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cli = common::mobipilot();
    let out = dir.join("report");
    let output = bench_run(
        &devices,
        &hermetic_path(&bin),
        &[
            "--target",
            "FAKE-IOS-9",
            "--primitive",
            "text-entry",
            "--flow",
            "login",
            "--cli",
            cli.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--warmup",
            "0",
            "--retries",
            "0",
        ],
    );
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let report = written(&out);
    let measured: Vec<(&str, Option<Fixture>, String)> = report
        .measurements
        .iter()
        .map(|m| (m.tool.as_str(), m.fixture, m.subject.to_string()))
        .collect();
    let on = |fixture, subject: &str| ("mobipilot", Some(fixture), subject.to_owned());
    assert_eq!(
        measured,
        [
            on(Fixture::SwiftUi, "text-entry"),
            on(Fixture::SwiftUi, "flow login"),
            on(Fixture::Expo, "text-entry"),
            on(Fixture::Expo, "flow login"),
        ]
    );
    for m in &report.measurements {
        assert_eq!(m.error, None, "{}", m.subject);
        assert_eq!(
            m.stats.map(|s| s.n),
            Some(1),
            "{}: {:?}",
            m.subject,
            m.samples
        );
    }

    let (code, stderr) = refused(
        &devices,
        &["--target", "FAKE-IOS-9", "--primitive", "typing"],
    );
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("invalid value 'typing'"), "{stderr}");
    let (code, stderr) = refused(
        &devices,
        &["--fake", "script.json", "--primitive", "text-entry"],
    );
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("cannot be used with"), "{stderr}");
}

/// The input method the run finds on the emulator: the image's stock keyboard.
const STOCK_IME: &str = "com.android.inputmethod.latin/.LatinIME";

/// The test input method agent-device selects for text entry.
const AGENT_DEVICE_IME: &str = "com.callstack.agentdevice.imehelper/.TestInputMethodService";

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Models the one Android device the tools share, in `tools`' directory: its
/// UI automation role, which `mobipilot`'s daemon, serving from `socket`,
/// holds while it runs and agent-device's snapshot helper holds until its
/// session is closed or its daemon stopped, and its input method, which
/// agent-device switches to its own and a fake `adb` reads and sets.
/// agent-device's input-method helper runs from its first session on, until
/// `adb` force-stops it; `session state-dir` touches none of these. A
/// baseline that finds the role held fails as Maestro's driver did on the
/// emulator; `mobipilot`, run through the returned wrapper around `cli`,
/// fails as its agent's attach does, and also when the input method is not
/// the one the run found.
fn shared_device(tools: &Tools, socket: &Path, cli: &Path) -> PathBuf {
    let bin = &tools.bin;
    fs::write(bin.join("ime"), format!("{STOCK_IME}\n")).unwrap();
    fs::write(
        bin.join("device.sh"),
        format!(
            r#"conflict() {{
  if [ "$tool" = agent-device ]; then
    echo "{{\"success\":false,\"error\":{{\"code\":\"COMMAND_FAILED\",\"message\":\"UiAutomationService already registered: $1\"}}}}"
  else
    echo "UiAutomationService already registered: $1" >&2
  fi
  exit 1
}}
if [ "$tool $1" = "agent-device close" ]; then
  rm -f "$dir/agent-device.helper"
  echo '{{"success":true,"data":{{"session":"mobipilot-bench"}}}}'
  exit 0
fi
if [ "$tool $1" = "agent-device daemon" ]; then
  rm -f "$dir/agent-device.helper"
  echo '{{"success":true,"data":{{"stopped":true,"mode":"graceful","clean":true}}}}'
  exit 0
fi
if [ "$tool $1" = "agent-device session" ]; then
  echo "{{\"success\":true,\"data\":{{\"stateDir\":\"$dir/agent-device-state\"}}}}"
  exit 0
fi
if [ -S '{socket}' ]; then conflict "the mobipilot daemon's agent holds it"; fi
if [ "$tool" = agent-device ]; then
  touch "$dir/agent-device.helper" "$dir/agent-device.imehelper"
  echo '{AGENT_DEVICE_IME}' > "$dir/ime"
elif [ -e "$dir/agent-device.helper" ]; then
  conflict "agent-device's snapshot helper holds it"
fi
"#,
            socket = socket.display()
        ),
    )
    .unwrap();
    executable(
        &bin.join("adb"),
        r#"#!/bin/sh
dir="${0%/*}"
echo "$@" >> "$dir/adb.log"
args="$*"
case "$args" in
*" shell settings get secure default_input_method") cat "$dir/ime" ;;
*" shell ime set "*) ime="${args##* ime set }"; echo "$ime" > "$dir/ime"; echo "Input method $ime selected for user #0" ;;
*" shell ps -A -o PID,NAME")
  echo "  PID NAME"
  echo "    1 init"
  if [ -e "$dir/agent-device.imehelper" ]; then echo "30694 com.callstack.agentdevice.imehelper"; fi ;;
*" shell am force-stop com.callstack.agentdevice.imehelper") rm -f "$dir/agent-device.imehelper" ;;
*) exit 1 ;;
esac
"#,
    );
    let wrapper = tools.dir.join("mobipilot");
    executable(
        &wrapper,
        &format!(
            r#"#!/bin/sh
dir='{bin}'
case " $* " in
*" --device "*)
  if [ -e "$dir/agent-device.helper" ]; then
    echo '{{"success":false,"data":null,"error":"another process holds UI automation, likely com.callstack.agentdevice.snapshothelper","code":"automation_conflict"}}'
    exit 1
  fi
  ime=$(cat "$dir/ime")
  if [ "$ime" != '{STOCK_IME}' ]; then
    echo "{{\"success\":false,\"data\":null,\"error\":\"the input method is $ime, not the one the run found\",\"code\":\"invalid_state\"}}"
    exit 1
  fi ;;
esac
exec '{cli}' "$@"
"#,
            bin = bin.display(),
            cli = cli.display()
        ),
    );
    wrapper
}

/// The tools in the order the run has them drive `target`: each flow's golden
/// check through every tool, then every series through every tool that
/// measures it, `mobipilot` first.
fn drivers(target: &Target, fixtures: &[Fixture], baselines: &[&str]) -> Vec<String> {
    let series = plan::series(target, fixtures);
    let mut order = Vec::new();
    let flows = series
        .iter()
        .filter(|s| matches!(s.subject, Subject::Flow(_)));
    for _ in flows {
        order.push("mobipilot");
        order.extend(baselines);
    }
    for s in &series {
        order.push("mobipilot");
        if let Subject::Flow(_) = s.subject {
            order.extend(baselines);
        }
    }
    order.into_iter().map(str::to_owned).collect()
}

/// Task 10.10: Android has one UI automation owner. `mobipilot`'s daemon
/// keeps its agent, and agent-device its snapshot helper, until told to let
/// go, and agent-device leaves its input method selected; on the emulator
/// Maestro's driver died because the agent held the role. The run hands the
/// emulator from each tool to the next between series, and once it is over:
/// the daemon is stopped and gone before a baseline starts, agent-device's
/// session is closed and its daemon stopped (task 10.27), and the input
/// method the run found is selected again.
/// The fake emulator takes 200 ms to stop, as the agent does, which the
/// daemon's `shutdown` waits for before it answers (task 8.16).
#[test]
fn a_run_hands_the_emulator_from_one_tool_to_the_next_between_series() {
    let devices = FakeDevices::new("android:emulator-5590").stopping(200);
    let tools = Tools::new("run-hand-off", Platform::Android, end_screen);
    let wrapper = shared_device(
        &tools,
        &devices.dir.join("daemon.sock"),
        &common::mobipilot(),
    );
    let out = tools.dir.join("report");
    let gates = relaxed_gates(&tools.dir);
    let output = bench_run(
        &devices,
        &hermetic_path(&tools.bin),
        &[
            "--target",
            "emulator-5590",
            "--fixture",
            "expo",
            "--cli",
            wrapper.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--warmup",
            "0",
            "--retries",
            "0",
            "--gates",
            gates.to_str().unwrap(),
        ],
    );
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    let json: Value = serde_json::from_str(
        &fs::read_to_string(out.join("report.json"))
            .unwrap_or_else(|e| panic!("no report ({e}): {stdout}\n{stderr}")),
    )
    .unwrap();
    let failed: Vec<String> = json["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| !m["error"].is_null() || m["stats"]["n"] != 1)
        .map(|m| {
            let errors = m["samples"]
                .as_array()
                .and_then(|samples| samples.iter().find_map(|s| s["errors"].get(0)))
                .cloned()
                .unwrap_or(Value::Null);
            format!(
                "{} {}: {} {}",
                m["tool"],
                common::subject_cell(m),
                m["error"],
                errors
            )
        })
        .collect();
    assert!(
        failed.is_empty(),
        "every series of every tool ran, but:\n{}",
        failed.join("\n")
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let report = written(&out);

    // A hand-off wherever the next tool differs, and one once the run is over.
    let target = Target::new("emulator-5590", TargetClass::AndroidEmulator);
    let order = drivers(
        &target,
        &[Fixture::Expo],
        &["maestro", "maestro-runner", "agent-device"],
    );
    let mut expected: Vec<(String, Value)> = order
        .windows(2)
        .filter(|pair| pair[0] != pair[1])
        .map(|pair| (pair[0].clone(), json!(pair[1])))
        .collect();
    expected.push((order.last().unwrap().clone(), Value::Null));
    let handoffs = json["handoffs"].as_array().cloned().unwrap_or_default();
    let happened: Vec<(String, Value)> = handoffs
        .iter()
        .map(|h| {
            (
                h["from"].as_str().unwrap_or("?").to_owned(),
                h["to"].clone(),
            )
        })
        .collect();
    assert_eq!(happened, expected);
    for handoff in &handoffs {
        assert_eq!(handoff["error"], Value::Null, "{handoff}");
        assert_eq!(handoff["target"], "emulator-5590", "{handoff}");
        let (released, input_method) = match handoff["from"].as_str() {
            Some("mobipilot") => (json!("stopped the daemon"), Value::Null),
            Some("agent-device") => (
                json!(
                    "closed agent-device session mobipilot-bench, stopped its daemon and \
                     force-stopped its input-method helper"
                ),
                json!(format!(
                    "{AGENT_DEVICE_IME} left selected, {STOCK_IME} set back"
                )),
            ),
            _ => (Value::Null, Value::Null),
        };
        assert_eq!(handoff["released"], released, "{handoff}");
        assert_eq!(handoff["input_method"], input_method, "{handoff}");
    }
    let closes = tools.closes("agent-device");
    let from_agent_device = happened
        .iter()
        .filter(|(from, _)| from == "agent-device")
        .count();
    assert_eq!(closes.len(), from_agent_device, "{closes:?}");
    assert_eq!(
        closes[0],
        "close --json --platform android --serial emulator-5590 --session mobipilot-bench"
    );

    // The emulator is left as the run found it.
    assert!(!devices.dir.join("daemon.sock").exists());
    assert!(!tools.bin.join("agent-device.helper").exists());
    assert!(!tools.bin.join("agent-device.imehelper").exists());
    assert_eq!(
        fs::read_to_string(tools.bin.join("ime")).unwrap().trim(),
        STOCK_IME
    );
    let md = fs::read_to_string(out.join("report.md")).unwrap();
    let table = common::table(&md, "Hand-offs");
    assert_eq!(table.rows.len(), handoffs.len());
    assert_eq!(report.measurements.len(), 10 + 3 * 4);
}

/// A failed run: its exit status and standard error.
fn refused(devices: &FakeDevices, args: &[&str]) -> (Option<i32>, String) {
    let dir = devices.dir.join("empty-bin");
    fs::create_dir_all(&dir).unwrap();
    let output = bench_run(devices, &hermetic_path(&dir), args);
    (output.status.code(), text(&output.stderr))
}

#[test]
fn a_target_mobipilot_does_not_list_is_refused_naming_the_connected_ones() {
    let devices = FakeDevices::new("android:emulator-5590");
    let cli = common::mobipilot();
    let out = common::scratch("run-unknown-target").join("report");
    let (code, stderr) = refused(
        &devices,
        &[
            "--target",
            "emulator-5592",
            "--cli",
            cli.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "no connected target is emulator-5592; mobipilot devices lists emulator-5590 \
             (android-emulator)"
        ),
        "{stderr}"
    );
    assert!(!out.join("report.json").exists());
}

#[test]
fn a_fixture_the_target_s_platform_lacks_is_refused() {
    let devices = FakeDevices::new("android:emulator-5590");
    let cli = common::mobipilot();
    let (code, stderr) = refused(
        &devices,
        &[
            "--target",
            "emulator-5590",
            "--fixture",
            "swiftui",
            "--cli",
            cli.to_str().unwrap(),
        ],
    );
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "the swiftui fixture does not run on emulator-5590, an android-emulator; its \
             fixtures are expo and compose"
        ),
        "{stderr}"
    );
}

#[test]
fn a_cli_that_is_not_there_is_refused() {
    let devices = FakeDevices::new("android:emulator-5590");
    let missing = devices.dir.join("nowhere").join("mobipilot");
    let (code, stderr) = refused(
        &devices,
        &[
            "--target",
            "emulator-5590",
            "--cli",
            missing.to_str().unwrap(),
        ],
    );
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!("{} is not an executable file", missing.display())),
        "{stderr}"
    );
}

#[test]
fn run_takes_targets_or_a_fake_script_but_not_both() {
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_mobipilot-bench"))
            .arg("run")
            .args(args)
            .output()
            .unwrap();
        (output.status.code(), text(&output.stderr))
    };
    let (code, stderr) = run(&[]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("--target <ID>"), "{stderr}");
    let (code, stderr) = run(&["--fake", "script.json", "--target", "emulator-5554"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("cannot be used with"), "{stderr}");
    let (code, stderr) = run(&["--target", "emulator-5554", "--tool", "maestro"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("invalid value 'maestro'"), "{stderr}");
}
