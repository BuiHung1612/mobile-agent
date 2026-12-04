//! Task 3.2 of `ci-benchmarks`: the benchmarks run in CI only on a schedule
//! or a manual dispatch, never on a push or a pull request (design D1), with
//! the dispatch's inputs, one job per suite and runner kind, the harness
//! jobs only when the suite asks for them and bounded by 90 minutes, and the
//! reports kept as artifacts for 90 days. Task 1.1 of `pass-4-fixes`: the
//! device-backed tests run the same way, on the runners of the benchmarks'
//! harness jobs (design D1), and a dispatch can narrow a run to one job, one
//! package and a test filter (task 3.4). Task 3.6 of `ci-benchmarks`: a
//! change to documentation alone skips CI's Linux and macOS jobs, whose
//! checks keep reporting, and the device tests' emulator teardown passes
//! once the runner's step has stopped the emulator. Task 1.2 of
//! `alpha-release`: the release workflow, dispatched with a version and in
//! dry-run mode by default, builds the binaries per target, attests and keeps
//! them, and verifies each download, with no cache (design D2); task 2.1: a
//! run that is not a dry run then publishes them in the `release`
//! environment's gate, its publish job alone writing; task 3.4: the npm
//! packages are packed from the attested tarballs and published with npm's
//! trusted publishing from the `release` environment; task 3.3: the crates
//! too, with crates.io's, every crate of the workspace after its
//! dependencies. The workflow files are read with an
//! outline of YAML's block mappings, enough for their keys: indentation opens
//! a key's children, a list item holds a value, and a block scalar's lines,
//! more indented than its key, are skipped; a job's steps are read as text.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

/// One key of a block mapping, its value on the same line, if any, and its
/// children: keys more indented beneath it, or list items.
#[derive(Debug, Default)]
struct Node {
    key: String,
    value: Option<String>,
    children: Vec<Node>,
    items: Vec<String>,
}

impl Node {
    /// The child `key`.
    fn get(&self, key: &str) -> &Node {
        self.children
            .iter()
            .find(|child| child.key == key)
            .unwrap_or_else(|| panic!("no key {key:?} under {:?}", self.key))
    }

    /// The node at `path`, keys separated by `/`.
    fn at(&self, path: &str) -> &Node {
        path.split('/').fold(self, |node, key| node.get(key))
    }

    /// The children's keys, in order.
    fn keys(&self) -> Vec<&str> {
        self.children
            .iter()
            .map(|child| child.key.as_str())
            .collect()
    }

    /// The value, unquoted.
    fn text(&self) -> &str {
        unquoted(
            self.value
                .as_deref()
                .unwrap_or_else(|| panic!("{:?} has no value", self.key)),
        )
    }
}

/// `text` without the double quotes around it, if it has them.
fn unquoted(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(text)
}

/// The outline of the YAML file at `path`, relative to the repository root.
fn outline(path: &str) -> Node {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let mut root = Node::default();
    // The path of open keys, each with its indentation.
    let mut open: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut scalar: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let content = line.trim();
        if let Some(at) = scalar {
            if content.is_empty() || indent > at {
                continue;
            }
            scalar = None;
        }
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        while open.last().is_some_and(|(at, _)| *at >= indent) {
            open.pop();
        }
        let parent = open
            .last()
            .map(|(_, path)| path.clone())
            .unwrap_or_default();
        let node = parent
            .iter()
            .fold(&mut root, |node, &i| &mut node.children[i]);
        if let Some(item) = content.strip_prefix("- ") {
            node.items.push(unquoted(item).to_owned());
            continue;
        }
        let Some((key, value)) = content.split_once(':') else {
            panic!("{path}: cannot outline {line:?}");
        };
        let value = value.trim();
        if value == "|" || value == ">" {
            scalar = Some(indent);
        }
        node.children.push(Node {
            key: unquoted(key.trim()).to_owned(),
            value: (!value.is_empty()).then(|| value.to_owned()),
            ..Node::default()
        });
        let mut path = parent;
        path.push(node.children.len() - 1);
        open.push((indent, path));
    }
    root
}

#[test]
fn the_benchmarks_workflow_runs_on_a_schedule_or_a_dispatch_and_never_on_a_push_or_a_pull_request()
{
    let workflow = outline(".github/workflows/benchmarks.yml");
    assert_eq!(workflow.get("on").keys(), ["schedule", "workflow_dispatch"]);
    // Weekly, on Sundays, off the start of the hour.
    let cron = &workflow.at("on/schedule").items;
    assert_eq!(cron.len(), 1, "{cron:?}");
    assert_eq!(cron[0], "cron: \"17 2 * * 0\"");

    let inputs = workflow.at("on/workflow_dispatch/inputs");
    assert_eq!(inputs.keys(), ["suite", "base", "head", "iterations"]);
    let suite = inputs.get("suite");
    assert_eq!(suite.get("type").text(), "choice");
    assert_eq!(suite.get("options").items, ["micro", "harness", "both"]);
    assert_eq!(suite.get("default").text(), "micro");
    for optional in ["base", "head", "iterations"] {
        assert_eq!(inputs.get(optional).get("required").text(), "false");
    }

    // One job resolves the refs; then one per suite and runner kind.
    let jobs = workflow.get("jobs");
    assert_eq!(
        jobs.keys(),
        [
            "resolve",
            "micro-linux",
            "micro-macos",
            "harness-simulator",
            "harness-emulator"
        ]
    );
    // Each runs unless the suite is the other one.
    for (job, runner, unless) in [
        ("micro-linux", "ubuntu-latest", "harness"),
        ("micro-macos", "macos-latest", "harness"),
        ("harness-simulator", "xcode-27", "micro"),
        ("harness-emulator", "ubuntu-latest", "micro"),
    ] {
        let job = jobs.get(job);
        assert_eq!(job.get("runs-on").text(), runner, "{}", job.key);
        assert_eq!(job.get("needs").text(), "resolve", "{}", job.key);
        assert_eq!(
            job.get("if").text(),
            format!("needs.resolve.outputs.suite != '{unless}'"),
            "{}",
            job.key
        );
        // Each keeps its reports for 90 days under its own name.
        let upload = job
            .get("steps")
            .items
            .iter()
            .filter(|item| item.starts_with("uses: actions/upload-artifact@"))
            .count();
        assert_eq!(upload, 1, "{}", job.key);
    }
    for job in ["harness-simulator", "harness-emulator"] {
        assert_eq!(jobs.get(job).get("timeout-minutes").text(), "90", "{job}");
    }
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/benchmarks.yml"),
    )
    .unwrap();
    assert_eq!(text.matches("retention-days: 90").count(), 4);
    for name in [
        "micro-linux",
        "micro-macos",
        "harness-simulator",
        "harness-emulator",
    ] {
        assert!(text.contains(&format!("name: {name}\n")), "{name}");
    }
    // The harness emulator boots on the measured AVD's device, whose display,
    // 1080x2400 at 420 dpi, the gates were measured on; without a profile
    // avdmanager makes a 320x640 display at 160 dpi.
    assert!(
        text.contains("profile: pixel_8\n"),
        "the harness emulator's AVD profile"
    );
}

#[test]
fn the_validation_workflow_runs_no_benchmark_and_says_where_they_are() {
    let ci = outline(".github/workflows/ci.yml");
    assert_eq!(
        ci.get("on").keys(),
        ["push", "pull_request", "workflow_dispatch"]
    );
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml"),
    )
    .unwrap();
    assert!(
        text.contains("benchmarks.yml"),
        "ci.yml names benchmarks.yml"
    );
    assert!(
        !text.contains("mobipilot-bench"),
        "ci.yml runs no benchmark"
    );
    assert!(!text.contains("just micro"), "ci.yml runs no benchmark");
}

/// The text of the workflow at `path`, relative to the repository root.
fn read(path: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
}

/// The steps of the job `job` in a workflow's `text`, each as its lines from
/// its `- ` at six spaces of indentation on.
fn steps(text: &str, job: &str) -> Vec<String> {
    let header = format!("  {job}:");
    let mut steps: Vec<String> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        if indent <= 2 && !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            inside = line == header;
            continue;
        }
        if !inside {
            continue;
        }
        if line.starts_with("      - ") {
            steps.push(format!("{line}\n"));
        } else if let Some(step) = steps.last_mut() {
            step.push_str(line);
            step.push('\n');
        }
    }
    steps
}

/// The one step of `steps` holding every text of `wanted`.
#[track_caller]
fn step_with<'a>(steps: &'a [String], wanted: &[&str]) -> &'a str {
    let found: Vec<&String> = steps
        .iter()
        .filter(|step| wanted.iter().all(|text| step.contains(text)))
        .collect();
    assert_eq!(found.len(), 1, "one step holds {wanted:?}: {found:#?}");
    found[0]
}

#[test]
fn the_device_tests_run_on_fresh_devices_on_a_schedule_or_a_dispatch_with_their_gates_set() {
    let workflow = outline(".github/workflows/device-tests.yml");
    assert_eq!(workflow.get("on").keys(), ["schedule", "workflow_dispatch"]);
    // Weekly, on Wednesdays, off the start of the hour and days from the
    // benchmarks' Sunday run.
    assert_eq!(workflow.at("on/schedule").items, ["cron: \"23 3 * * 3\""]);
    // A second run waits for the first.
    assert_eq!(
        workflow.at("concurrency/cancel-in-progress").text(),
        "false"
    );
    // A shared runner is not the host the tests' millisecond bounds were set
    // for: both jobs record those measurements without judging them.
    assert_eq!(workflow.at("env/MOBIPILOT_HOST_GATES").text(), "off");

    // One job per device, on the runner of the benchmarks' harness job that
    // provisions the same device. The Simulator's tests boot devices of their
    // own, one per test binary that needs a first boot, each taking minutes
    // on the runner, so its job is bounded at 150 minutes, the emulator's at
    // 90.
    let benchmarks = outline(".github/workflows/benchmarks.yml");
    let jobs = workflow.get("jobs");
    assert_eq!(jobs.keys(), ["simulator", "emulator"]);
    for (job, harness, bound) in [
        ("simulator", "harness-simulator", "150"),
        ("emulator", "harness-emulator", "90"),
    ] {
        let harness = benchmarks.at(&format!("jobs/{harness}"));
        assert_eq!(
            jobs.at(&format!("{job}/runs-on")).text(),
            harness.get("runs-on").text(),
            "{job}"
        );
        assert_eq!(
            jobs.at(&format!("{job}/timeout-minutes")).text(),
            bound,
            "{job}"
        );
    }

    let text = read(".github/workflows/device-tests.yml");
    let benchmarks_text = read(".github/workflows/benchmarks.yml");
    for job in ["simulator", "emulator"] {
        let steps = steps(&text, job);
        // The tests the dispatch asks for, every test of the workspace on a
        // schedule, past a failure.
        step_with(
            &steps,
            &["cargo test $TEST_SCOPE --no-fail-fast -- $TEST_FILTER"],
        );
        // The counts per crate in the summary, whatever happened.
        step_with(
            &steps,
            &[
                "if: always()",
                "scripts/test-summary.sh",
                "$GITHUB_STEP_SUMMARY",
            ],
        );
    }

    // The Simulator: created as the benchmarks' is, its UDID the gate, both
    // fixtures installed, and deleted whatever happened.
    let simulator = steps(&text, "simulator");
    let created = step_with(&simulator, &["xcrun simctl create"]);
    assert!(created.contains("\"iPhone 17\""), "{created}");
    assert!(
        created.contains("MOBIPILOT_SIM_UDID=") && created.contains("$GITHUB_ENV"),
        "{created}"
    );
    for fixture in ["$MOBIPILOT_SWIFTUI_APP", "$MOBIPILOT_EXPO_APP"] {
        assert!(
            created.contains(&format!(
                "xcrun simctl install \"$MOBIPILOT_SIM_UDID\" \"{fixture}\""
            )),
            "{created}"
        );
    }
    step_with(
        &simulator,
        &[
            "if: always()",
            "xcrun simctl delete \"$MOBIPILOT_SIM_UDID\"",
        ],
    );

    // The emulator: booted by the same pinned runner as the benchmarks', with
    // its controller on, on a Pixel 8, its serial the gate, both fixtures
    // installed, and shut down whatever happened.
    let emulator = steps(&text, "emulator");
    let runner = benchmarks_text
        .lines()
        .find(|line| line.contains("uses: reactivecircus/android-emulator-runner@"))
        .expect("benchmarks.yml boots its emulator through the runner")
        .trim();
    let booted = step_with(&emulator, &[runner]);
    assert!(booted.contains("-grpc 8554 -grpc-use-token"), "{booted}");
    // The measured AVD's display, 1080x2400 at 420 dpi, which the Android
    // driver's tests assume.
    assert!(booted.contains("profile: pixel_8\n"), "{booted}");
    for apk in ["$COMPOSE_APK", "$EXPO_APK"] {
        assert!(
            booted.contains(&format!("adb -s emulator-5554 install -r \"{apk}\"")),
            "{booted}"
        );
    }
    assert_eq!(
        jobs.at("emulator/env/MOBIPILOT_ANDROID_SERIAL").text(),
        "emulator-5554"
    );
    // The runner's step stops the emulator when its script ends, and adb can
    // still list emulator-5554 once the console `emu kill` talks to has
    // closed: the teardown kills only an emulator whose console on port 5554
    // answers, and a kill that fails because the console closed in between
    // passes.
    let teardown = step_with(&emulator, &["if: always()", "emu kill"]);
    assert!(
        teardown.contains("(exec 3<> /dev/tcp/127.0.0.1/5554)"),
        "{teardown}"
    );
    assert!(teardown.contains("if ! console; then"), "{teardown}");
    assert!(
        teardown.contains(
            "elif ! \"$ANDROID_HOME/platform-tools/adb\" -s emulator-5554 emu kill && console; then"
        ),
        "{teardown}"
    );
    assert!(teardown.contains("exit 1\n"), "{teardown}");
    assert!(!teardown.contains(" devices "), "{teardown}");
}

#[test]
fn a_device_tests_dispatch_picks_its_runners_its_package_and_its_tests() {
    let workflow = outline(".github/workflows/device-tests.yml");
    let inputs = workflow.at("on/workflow_dispatch/inputs");
    assert_eq!(inputs.keys(), ["tests", "crate", "runner"]);
    for optional in ["tests", "crate"] {
        let input = inputs.get(optional);
        assert_eq!(input.get("type").text(), "string", "{optional}");
        assert_eq!(input.get("required").text(), "false", "{optional}");
    }
    let runner = inputs.get("runner");
    assert_eq!(runner.get("type").text(), "choice");
    assert_eq!(
        runner.get("options").items,
        ["simulator", "emulator", "both"]
    );
    assert_eq!(runner.get("default").text(), "both");

    // Each job runs unless the dispatch asks for the other one alone; a
    // scheduled run has no inputs and runs both.
    let jobs = workflow.get("jobs");
    for (job, other) in [("simulator", "emulator"), ("emulator", "simulator")] {
        assert_eq!(
            jobs.at(&format!("{job}/if")).text(),
            format!("inputs.runner != '{other}'"),
            "{job}"
        );
    }

    // The package and the filter reach the shell through the environment,
    // checked before they become its words: the package as the scope, the
    // whole workspace without one, and the filter after `--`, every test
    // without one.
    let text = read(".github/workflows/device-tests.yml");
    for job in ["simulator", "emulator"] {
        let steps = steps(&text, job);
        let resolve = step_with(&steps, &["TEST_SCOPE=", "TEST_FILTER="]);
        for wanted in [
            "CRATE: ${{ inputs.crate }}",
            "TESTS: ${{ inputs.tests }}",
            "::error::",
            "$GITHUB_ENV",
            "TEST_SCOPE=--workspace",
            "TEST_SCOPE=-p $CRATE",
        ] {
            assert!(resolve.contains(wanted), "{job}: {wanted} in {resolve}");
        }
        // The build of the test binaries, whose messages name each binary's
        // package for the summary, covers the same scope.
        step_with(&steps, &["cargo test $TEST_SCOPE --no-run"]);
        assert!(
            !steps.iter().any(|step| step.contains("--workspace --no")),
            "{job}: no step tests the whole workspace whatever the dispatch asked"
        );
    }
}

/// Task 3.6 of `ci-benchmarks`: a change to documentation alone skips CI's
/// Linux and macOS jobs at the job level, so that their checks, which the
/// ruleset `main` requires, report skipped, which passes them, rather than
/// missing, as a workflow-level path filter would leave them. A first job
/// classifies the change; the heavy jobs run unless it answered
/// documentation alone, so that a classifier that failed runs them; Audit
/// runs on every change and holds the documentation's own checks.
#[test]
fn a_change_to_documentation_alone_skips_the_heavy_ci_jobs_and_keeps_their_checks_reporting() {
    let ci = outline(".github/workflows/ci.yml");
    let jobs = ci.get("jobs");
    assert_eq!(
        jobs.keys(),
        ["changes", "audit", "linux", "macos-26", "macos-27"]
    );
    let text = read(".github/workflows/ci.yml");

    // The classifier: quick, reading the contents alone, on a pull request's
    // merge commit and its two parents; a push to main and a dispatch always
    // count as code.
    let changes = jobs.get("changes");
    assert_eq!(changes.get("runs-on").text(), "ubuntu-latest");
    assert_eq!(changes.get("timeout-minutes").text(), "5");
    assert_eq!(changes.at("permissions/contents").text(), "read");
    assert_eq!(
        changes.at("outputs/code").text(),
        "${{ steps.classify.outputs.code }}"
    );
    let classifier = steps(&text, "changes");
    let checkout = step_with(&classifier, &["uses: actions/checkout@"]);
    for wanted in [
        "if: github.event_name == 'pull_request'",
        "fetch-depth: 2\n",
    ] {
        assert!(checkout.contains(wanted), "{wanted} in {checkout}");
    }
    let classify = step_with(&classifier, &["id: classify"]);
    for wanted in [
        "EVENT: ${{ github.event_name }}",
        "scripts/ci-changes.sh HEAD^1 HEAD >> \"$GITHUB_OUTPUT\"",
        "echo \"code=true\" >> \"$GITHUB_OUTPUT\"",
    ] {
        assert!(classify.contains(wanted), "{wanted} in {classify}");
    }

    // The required checks are the jobs' names, one job each: a job's `if` is
    // evaluated before its matrix expands, so a skipped matrix job would
    // report one check under its unexpanded name and leave the legs' checks
    // missing.
    let names: Vec<&str> = ["audit", "linux", "macos-26", "macos-27"]
        .iter()
        .map(|job| jobs.at(&format!("{job}/name")).text())
        .collect();
    assert_eq!(
        names,
        ["Audit", "Linux", "macOS (Xcode 26)", "macOS (Xcode 27)"]
    );
    for job in ["changes", "audit", "linux", "macos-26", "macos-27"] {
        assert!(
            !jobs.get(job).keys().contains(&"strategy"),
            "{job} has no matrix"
        );
    }
    for job in ["linux", "macos-26", "macos-27"] {
        let heavy = jobs.get(job);
        assert_eq!(heavy.get("needs").text(), "changes", "{job}");
        assert_eq!(
            heavy.get("if").text(),
            "${{ !cancelled() && needs.changes.outputs.code != 'false' }}",
            "{job}"
        );
    }

    // The two macOS jobs run the same steps, each on its image with its
    // Xcode.
    let macos = steps(&text, "macos-26");
    assert!(macos.len() > 5, "{macos:#?}");
    // The blank line between the jobs aside.
    let trimmed = |steps: &[String]| -> Vec<String> {
        steps
            .iter()
            .map(|step| step.trim_end().to_owned())
            .collect()
    };
    assert_eq!(trimmed(&macos), trimmed(&steps(&text, "macos-27")));
    for (job, runner, xcode) in [
        ("macos-26", "macos-26", "26"),
        ("macos-27", "xcode-27", "27"),
    ] {
        let leg = jobs.get(job);
        assert_eq!(leg.get("runs-on").text(), runner, "{job}");
        assert_eq!(leg.at("env/XCODE_MAJOR").text(), xcode, "{job}");
        assert_eq!(leg.get("timeout-minutes").text(), "30", "{job}");
    }
    step_with(&macos, &["just validate", "FIXTURES: expo,swiftui"]);

    // Audit runs on every change, and with it the checks a change to the
    // documentation needs: the publish scan and the OpenSpec validation, the
    // commands of the justfile's recipes.
    let audit = jobs.get("audit");
    for key in ["needs", "if"] {
        assert!(!audit.keys().contains(&key), "audit has no {key}");
    }
    let audit_steps = steps(&text, "audit");
    step_with(&audit_steps, &["npm ci --prefix .github/tools"]);
    step_with(&audit_steps, &["run: scripts/check-public.sh"]);
    step_with(&audit_steps, &["run: openspec validate --all --strict"]);
    let justfile = read("justfile");
    assert!(
        justfile.contains("\ncheck-public:\n    scripts/check-public.sh\n"),
        "just check-public runs the script"
    );
    assert!(
        justfile.contains("\nopenspec-validate:\n    openspec validate --all --strict\n"),
        "just openspec-validate runs the validation"
    );
}

/// The targets of the release, each with the runner that builds it and
/// runs its binaries: the Mac with Xcode on the image of CI's Xcode 27 job,
/// and both Linux architectures on the oldest Ubuntu GitHub hosts, whose
/// glibc the binaries then need at least (docs/research/alpha-release.md).
const RELEASE_TARGETS: [(&str, &str); 3] = [
    ("aarch64-apple-darwin", "xcode-27"),
    ("x86_64-unknown-linux-gnu", "ubuntu-22.04"),
    ("aarch64-unknown-linux-gnu", "ubuntu-22.04-arm"),
];

/// Task 1.2 of `alpha-release` (design D2): the release workflow runs on a
/// dispatch alone, naming the version and in dry-run mode unless told
/// otherwise, one run at a time and never cancelled; the Android agent's
/// jar is built once for every daemon, and each target's job builds the
/// three binaries for the version, packs them with the notices and their
/// SHA-256 sums, attests them and keeps them for 90 days; a job per target
/// then downloads every tarball, verifies its attestation and runs its own
/// binaries. No job uses a cache.
#[test]
fn the_release_workflow_builds_attests_and_verifies_the_binaries_on_a_dispatch() {
    let workflow = outline(".github/workflows/release.yml");
    assert_eq!(workflow.get("on").keys(), ["workflow_dispatch"]);
    let inputs = workflow.at("on/workflow_dispatch/inputs");
    assert_eq!(inputs.keys(), ["version", "dry_run"]);
    assert_eq!(inputs.at("version/type").text(), "string");
    assert_eq!(inputs.at("version/required").text(), "true");
    assert_eq!(inputs.at("dry_run/type").text(), "boolean");
    assert_eq!(inputs.at("dry_run/default").text(), "true");
    assert_eq!(
        workflow.at("concurrency/group").text(),
        "${{ github.workflow }}"
    );
    assert_eq!(
        workflow.at("concurrency/cancel-in-progress").text(),
        "false"
    );

    let jobs = workflow.get("jobs");
    assert_eq!(
        jobs.keys(),
        [
            "jar",
            "build",
            "verify",
            "gate",
            "publish",
            "npm-package",
            "publish-npm",
            "publish-crates"
        ]
    );
    let matrix: Vec<String> = RELEASE_TARGETS
        .iter()
        .map(|(target, runner)| format!("{{ target: {target}, runner: {runner} }}"))
        .collect();
    for (job, needs) in [("build", "jar"), ("verify", "build")] {
        let job = jobs.get(job);
        assert_eq!(job.get("needs").text(), needs, "{}", job.key);
        assert_eq!(
            job.get("runs-on").text(),
            "${{ matrix.runner }}",
            "{}",
            job.key
        );
        assert_eq!(job.at("strategy/fail-fast").text(), "false", "{}", job.key);
        assert_eq!(
            job.at("strategy/matrix/include").items,
            matrix,
            "{}",
            job.key
        );
    }
    // The Mac's binaries carry the Simulator reader built by the Xcode of
    // CI's Xcode 27 job.
    let ci = outline(".github/workflows/ci.yml");
    assert_eq!(RELEASE_TARGETS[0].1, ci.at("jobs/macos-27/runs-on").text());
    // Attesting needs an OIDC token and the attestations scope, on the
    // build job alone; verify reads.
    // The scope without the comment that explains it.
    let scope = |path: &str| -> String {
        let value = jobs.at(path).text();
        value.split(" #").next().unwrap_or(value).trim().to_owned()
    };
    assert_eq!(scope("build/permissions/id-token"), "write");
    assert_eq!(scope("build/permissions/attestations"), "write");
    assert_eq!(scope("verify/permissions/attestations"), "read");

    let text = read(".github/workflows/release.yml");
    // The jar: built once, from agent-android, and handed to each build.
    let jar = steps(&text, "jar");
    step_with(&jar, &["run: agent-android/build.sh"]);
    step_with(
        &jar,
        &["uses: actions/upload-artifact@", "name: agent-android-jar"],
    );
    let build = steps(&text, "build");
    step_with(
        &build,
        &[
            "uses: actions/download-artifact@",
            "name: agent-android-jar",
        ],
    );
    // The version reaches the CLI through the environment, never inline.
    let compile = step_with(&build, &["cargo build --release --locked"]);
    for wanted in [
        "-p mobipilot -p mobipilot-daemon -p mobipilot-mcp",
        "--target \"$TARGET\"",
        "MOBIPILOT_RELEASE: ${{ inputs.version }}",
        "MOBIPILOT_JAR:",
    ] {
        assert!(compile.contains(wanted), "{wanted} in {compile}");
    }
    let pack = step_with(&build, &["tar -czf"]);
    for wanted in [
        "mobipilot-$VERSION-$TARGET",
        "THIRD-PARTY-NOTICES.md",
        "shasum -a 256",
        "SHA256SUMS",
        // The tarball's own sum, beside it, which the release carries.
        "> \"$name.tar.gz.sha256\"",
    ] {
        assert!(pack.contains(wanted), "{wanted} in {pack}");
    }
    let attest = step_with(&build, &["uses: actions/attest@"]);
    assert!(attest.contains("subject-path:"), "{attest}");
    let upload = step_with(&build, &["uses: actions/upload-artifact@"]);
    for wanted in [
        "retention-days: 90",
        "if-no-files-found: error",
        "${{ env.NAME }}.tar.gz\n",
        "${{ env.NAME }}.tar.gz.sha256\n",
    ] {
        assert!(upload.contains(wanted), "{wanted} in {upload}");
    }
    let verify = steps(&text, "verify");
    step_with(
        &verify,
        &["uses: actions/download-artifact@", "pattern: mobipilot-*"],
    );
    let attested = step_with(&verify, &["gh attestation verify"]);
    for wanted in [
        "--signer-workflow \"$GITHUB_REPOSITORY/.github/workflows/release.yml\"",
        "--source-digest \"$GITHUB_SHA\"",
        "--deny-self-hosted-runners",
    ] {
        assert!(attested.contains(wanted), "{wanted} in {attested}");
    }
    // Every tarball's sum is checked beside its attestation.
    assert!(
        attested.contains("shasum -a 256 -c \"$tarball.sha256\""),
        "{attested}"
    );
    let ran = step_with(&verify, &["./mobipilot --version"]);
    assert!(ran.contains("shasum -a 256 -c SHA256SUMS"), "{ran}");

    // No cache: none of the cache actions, and every tool's own cache off.
    for cache in ["actions/cache", "rust-cache", "cache-dependency-path"] {
        assert!(!text.contains(cache), "release.yml uses {cache}");
    }
    for line in text.lines() {
        if let Some(value) = line.trim().strip_prefix("cache: ") {
            assert_eq!(value, "false", "{line}");
        }
    }
}

/// Task 2.1 of `alpha-release` (design D2): a run that is not a dry run
/// publishes once every target is built and verified and the `release`
/// environment's reviewer has approved its gate, a job that does nothing
/// else and so ends the commit's deployment to `release` with success, which
/// the tag ruleset requires before a `v*` tag, a deployment in progress
/// being refused. The publish job after it, the one job of the workflow that
/// writes and with no cache, refuses a version other than the workspace's or
/// a changelog without the version's dated section before it touches
/// anything, creates a draft pre-release for `v<version>` on the dispatched
/// commit with the changelog's section as its notes, the three tarballs,
/// their sums and the notices, then publishes it, which creates the tag, and
/// reads the tag and the release back. The first job makes the same check
/// when the run publishes, so that a refused version builds nothing.
#[test]
fn the_release_workflow_publishes_a_draft_pre_release_after_the_release_gate_unless_a_dry_run() {
    let workflow = outline(".github/workflows/release.yml");
    let gate = workflow.at("jobs/gate");
    assert_eq!(gate.get("needs").text(), "[build, verify]");
    assert_eq!(gate.get("if").text(), "inputs.dry_run == false");
    assert_eq!(gate.get("environment").text(), "release");
    assert_eq!(gate.get("permissions").keys(), ["contents"]);
    assert_eq!(gate.at("permissions/contents").text(), "read");
    let text = read(".github/workflows/release.yml");
    let gating = steps(&text, "gate");
    assert_eq!(gating.len(), 1, "{gating:#?}");
    assert!(gating[0].contains("run: echo "), "{}", gating[0]);

    let publish = workflow.at("jobs/publish");
    assert_eq!(publish.get("needs").text(), "gate");
    assert_eq!(publish.get("if").text(), "inputs.dry_run == false");
    assert_eq!(publish.get("runs-on").text(), "ubuntu-latest");
    // Its own deployment would be in progress when it creates the tag.
    assert!(
        !publish.keys().contains(&"environment"),
        "{:?}",
        publish.keys()
    );
    // contents: write alone, to create the release and with it the tag.
    assert_eq!(publish.get("permissions").keys(), ["contents"]);
    let contents = publish.at("permissions/contents").text();
    assert_eq!(contents.split(" #").next().unwrap().trim(), "write");

    let publishing = steps(&text, "publish");
    let position = |wanted: &[&str]| -> usize {
        let step = step_with(&publishing, wanted);
        publishing.iter().position(|s| s == step).unwrap()
    };
    let checkout = position(&["uses: actions/checkout@"]);
    let check = position(&["scripts/release-notes.sh \"$VERSION\" > \"$RUNNER_TEMP/notes.md\""]);
    let download = position(&["uses: actions/download-artifact@", "pattern: mobipilot-*"]);
    let draft =
        position(&["gh release create \"$TAG\" --draft --prerelease --target \"$GITHUB_SHA\""]);
    let undraft = position(&["gh release edit \"$TAG\" --draft=false"]);
    let read_back = position(&["git ls-remote", "isPrerelease"]);
    assert!(
        checkout < check
            && check < download
            && download < draft
            && draft < undraft
            && undraft < read_back,
        "{checkout} {check} {download} {draft} {undraft} {read_back}"
    );
    assert!(
        text.contains("TAG: v${{ inputs.version }}\n"),
        "the tag is v<version>"
    );
    let assets = &publishing[download + 1..=draft].join("");
    let created = &publishing[draft];
    for wanted in [
        "--title \"mobipilot $VERSION\"",
        "--notes-file \"$RUNNER_TEMP/notes.md\"",
        "mobipilot-*.tar.gz mobipilot-*.tar.gz.sha256",
        "THIRD-PARTY-NOTICES.md",
    ] {
        assert!(created.contains(wanted), "{wanted} in {created}");
    }
    // Three tarballs and their three sums, checked before they go up; a
    // release or a tag the version already has is refused.
    for wanted in [
        "shasum -a 256 -c",
        "!= 3",
        "git ls-remote",
        "gh release view \"$TAG\"",
    ] {
        assert!(assets.contains(wanted), "{wanted} in {assets}");
    }
    // The tag read back is the dispatched commit's.
    assert!(
        publishing[read_back].contains("\"$GITHUB_SHA\""),
        "{}",
        publishing[read_back]
    );
    let summary = step_with(&publishing, &["GITHUB_STEP_SUMMARY"]);
    assert!(summary.contains("isPrerelease"), "{summary}");

    // The first job refuses the same before any build, when the run publishes.
    let jar = steps(&text, "jar");
    let early = step_with(&jar, &["scripts/release-notes.sh \"$VERSION\" > /dev/null"]);
    assert!(early.contains("DRY_RUN: ${{ inputs.dry_run }}"), "{early}");
    assert!(
        !text.contains("no publishing job"),
        "release.yml still refuses to publish"
    );
}

/// Task 3.4 of `alpha-release` (design D7): once every target is built and
/// verified, the npm-package job downloads the three tarballs, verifies
/// their attestations and sums again and packs the four npm packages from
/// them with `npm/pack.sh`, which builds nothing and checks each package's
/// list, and keeps them as an artifact with their sums. The publish-npm job
/// publishes them after the release is published, in the `release`
/// environment, whose reviewer approves it, with an OIDC token for npm's
/// trusted publishing and provenance and no npm token, the platform
/// packages first and the launcher last, under the prerelease's tag; a dry
/// run publishes with `--dry-run`, outside the environment, without the gate
/// or the release. Neither job uses a cache, and the second checks out
/// nothing.
#[test]
fn the_release_workflow_packs_the_npm_packages_from_the_attested_tarballs_and_publishes_them_with_trusted_publishing()
 {
    let workflow = outline(".github/workflows/release.yml");
    let text = read(".github/workflows/release.yml");
    // The scope without the comment that explains it.
    let scope = |job: &Node, key: &str| -> String {
        let value = job.at(&format!("permissions/{key}")).text();
        value.split(" #").next().unwrap_or(value).trim().to_owned()
    };
    let node = |steps: &[String]| {
        let setup = step_with(steps, &["uses: actions/setup-node@"]);
        for wanted in ["node-version: 24.22.1\n", "package-manager-cache: false\n"] {
            assert!(setup.contains(wanted), "{wanted} in {setup}");
        }
        assert!(!setup.contains("registry-url"), "{setup}");
    };

    let package = workflow.at("jobs/npm-package");
    assert_eq!(package.get("needs").text(), "[build, verify]");
    assert!(
        !package.keys().contains(&"if"),
        "a dry run packs too: {:?}",
        package.keys()
    );
    assert_eq!(package.get("runs-on").text(), "ubuntu-latest");
    assert_eq!(
        package.get("permissions").keys(),
        ["contents", "attestations"]
    );
    assert_eq!(scope(package, "contents"), "read");
    assert_eq!(scope(package, "attestations"), "read");
    let packing = steps(&text, "npm-package");
    step_with(&packing, &["uses: actions/checkout@"]);
    node(&packing);
    step_with(
        &packing,
        &["uses: actions/download-artifact@", "pattern: mobipilot-*"],
    );
    let attested = step_with(&packing, &["gh attestation verify"]);
    for wanted in [
        "--signer-workflow \"$GITHUB_REPOSITORY/.github/workflows/release.yml\"",
        "--source-digest \"$GITHUB_SHA\"",
        "--deny-self-hosted-runners",
        "shasum -a 256 -c \"$tarball.sha256\"",
        "!= 3",
    ] {
        assert!(attested.contains(wanted), "{wanted} in {attested}");
    }
    let packed = step_with(&packing, &["npm/pack.sh \"$VERSION\""]);
    assert!(packed.contains("GITHUB_STEP_SUMMARY"), "{packed}");
    let kept = step_with(
        &packing,
        &["uses: actions/upload-artifact@", "name: npm-packages"],
    );
    for wanted in [
        "retention-days: 90",
        "if-no-files-found: error",
        "/npm/*.tgz\n",
        "/npm/SHA256SUMS\n",
    ] {
        assert!(kept.contains(wanted), "{wanted} in {kept}");
    }

    let publish = workflow.at("jobs/publish-npm");
    assert_eq!(publish.get("needs").text(), "[publish, npm-package]");
    assert_eq!(
        publish.get("if").text(),
        "${{ !cancelled() && needs.npm-package.result == 'success' && (inputs.dry_run || needs.publish.result == 'success') }}"
    );
    // The release environment's reviewer approves a run that publishes; a dry run has no environment.
    assert_eq!(
        publish.get("environment").text(),
        "${{ !inputs.dry_run && 'release' || '' }}"
    );
    assert_eq!(publish.get("runs-on").text(), "ubuntu-latest");
    assert_eq!(publish.get("permissions").keys(), ["contents", "id-token"]);
    assert_eq!(scope(publish, "contents"), "read");
    assert_eq!(scope(publish, "id-token"), "write");
    assert_eq!(publish.at("env/DRY_RUN").text(), "${{ inputs.dry_run }}");
    let publishing = steps(&text, "publish-npm");
    assert!(
        !publishing
            .iter()
            .any(|step| step.contains("uses: actions/checkout@")),
        "publish-npm checks out nothing"
    );
    node(&publishing);
    step_with(
        &publishing,
        &["uses: actions/download-artifact@", "name: npm-packages"],
    );
    let npm = step_with(&publishing, &["npm publish"]);
    for wanted in [
        "shasum -a 256 -c SHA256SUMS",
        "for package in cli-darwin-arm64 cli-linux-x64 cli-linux-arm64 cli; do",
        "--provenance --access public --tag \"$tag\"",
        "if [ \"$DRY_RUN\" = true ]; then",
        "--dry-run",
        "npm view",
        "11.5.1",
    ] {
        assert!(npm.contains(wanted), "{wanted} in {npm}");
    }
    // Trusted publishing alone: no npm token anywhere in the workflow.
    for token in ["NPM_TOKEN", "NODE_AUTH_TOKEN", "_authToken", "secrets."] {
        assert!(!text.contains(token), "release.yml names {token}");
    }
}

/// The crates the publish-crates job publishes, in its order: the lines of
/// its `CRATES` block, one name each.
fn release_crates(text: &str) -> Vec<String> {
    let header = "      CRATES: |\n";
    let at = text
        .find(header)
        .expect("release.yml lists the crates under CRATES");
    text[at + header.len()..]
        .lines()
        .take_while(|line| line.starts_with("        ") && !line.trim().is_empty())
        .map(|line| line.trim().to_owned())
        .collect()
}

/// Task 3.3 of `alpha-release` (design D6): the publish-crates job publishes
/// the crates after the release is published, so that crates.io never holds
/// a version the release lacks, in the `release` environment, whose
/// reviewer approves it, with crates.io's trusted publishing:
/// `rust-lang/crates-io-auth-action` exchanges the job's OIDC token for a
/// crates.io token that lasts 30 minutes, and no other token exists. Each
/// crate, in the order of its list, is published with `cargo publish
/// --locked` unless crates.io's API holds its version already, so that a
/// run that stopped halfway can be run again, and the job's summary names
/// each crate's outcome. A dry run, outside the environment and without the
/// exchange, packages and verifies every crate at once with `cargo publish
/// --dry-run --workspace --locked`, which builds each against the others'
/// packages, as a crate's own dry run cannot when its dependencies' version
/// is not on crates.io yet. The toolchain is rust-toolchain.toml's, and
/// nothing is cached.
#[test]
fn the_release_workflow_publishes_the_crates_after_the_release_with_crates_io_trusted_publishing() {
    let workflow = outline(".github/workflows/release.yml");
    let text = read(".github/workflows/release.yml");
    let job = workflow.at("jobs/publish-crates");
    assert_eq!(job.get("needs").text(), "[publish, verify]");
    assert_eq!(
        job.get("if").text(),
        "${{ !cancelled() && needs.verify.result == 'success' && (inputs.dry_run || needs.publish.result == 'success') }}"
    );
    // The release environment's reviewer approves a run that publishes; a dry run has no environment.
    assert_eq!(
        job.get("environment").text(),
        "${{ !inputs.dry_run && 'release' || '' }}"
    );
    assert_eq!(job.get("runs-on").text(), "ubuntu-latest");
    let scope = |key: &str| -> String {
        let value = job.at(&format!("permissions/{key}")).text();
        value.split(" #").next().unwrap_or(value).trim().to_owned()
    };
    assert_eq!(job.get("permissions").keys(), ["contents", "id-token"]);
    assert_eq!(scope("contents"), "read");
    assert_eq!(scope("id-token"), "write");
    assert_eq!(job.at("env/DRY_RUN").text(), "${{ inputs.dry_run }}");
    assert_eq!(
        release_crates(&text),
        [
            "mobipilot-protocol",
            "mobipilot-wire",
            "mobipilot-simulator-reader",
            "mobipilot-mirror",
            "mobipilot-ios-runner",
            "mobipilot-android",
            "mobipilot-simulator",
            "mobipilot-ios",
            "mobipilot-daemon",
            "mobipilot",
            "mobipilot-mcp",
        ]
    );

    let publishing = steps(&text, "publish-crates");
    let position = |wanted: &[&str]| -> usize {
        let step = step_with(&publishing, wanted);
        publishing.iter().position(|s| s == step).unwrap()
    };
    let checkout = position(&["uses: actions/checkout@"]);
    assert!(
        publishing[checkout].contains("persist-credentials: false"),
        "{}",
        publishing[checkout]
    );
    let toolchain = position(&["rustup toolchain install --no-self-update"]);
    let dry_run = position(&["run: cargo publish --dry-run --workspace --locked\n"]);
    assert!(
        publishing[dry_run].contains("if: inputs.dry_run\n"),
        "{}",
        publishing[dry_run]
    );
    let auth = position(&["uses: rust-lang/crates-io-auth-action@"]);
    for wanted in ["id: auth\n", "if: ${{ !inputs.dry_run }}\n"] {
        assert!(
            publishing[auth].contains(wanted),
            "{wanted} in {}",
            publishing[auth]
        );
    }
    let publish = position(&["cargo publish --locked -p \"$crate\""]);
    assert!(
        checkout < toolchain && toolchain < dry_run && dry_run < auth && auth < publish,
        "{checkout} {toolchain} {dry_run} {auth} {publish}"
    );
    let published = &publishing[publish];
    for wanted in [
        "CARGO_REGISTRY_TOKEN: ${{ steps.auth.outputs.token }}\n",
        "cargo metadata",
        "https://crates.io/api/v1/crates/$1/$version",
        "200)",
        "404)",
        "if [ \"$DRY_RUN\" = true ]; then",
        "\"$VERSION\"",
        "GITHUB_STEP_SUMMARY",
    ] {
        assert!(published.contains(wanted), "{wanted} in {published}");
    }
    // Every crate verified by its build before it goes up.
    assert!(
        !text.contains("--no-verify"),
        "release.yml skips a verification"
    );
    // The exchanged token alone: none stored in the repository's secrets.
    assert_eq!(
        text.matches("CARGO_REGISTRY_TOKEN").count(),
        1,
        "the token reaches the publish step alone"
    );
}

/// Task 3.3 of `alpha-release` (design D6): the publish-crates job's list
/// names every package of the workspace that publishes, each after the
/// workspace packages it depends on: its normal and build dependencies and
/// the dev-dependencies that carry a version, which Cargo keeps in the
/// package, so crates.io has to hold them first; a dev-dependency with a
/// path alone is left out of the package. Read from `cargo metadata`, so
/// that a crate added to the workspace, or a dependency added between two,
/// fails here rather than in the release's run, after the release.
#[test]
fn the_release_workflow_publishes_every_crate_of_the_workspace_after_its_dependencies() {
    let listed = release_crates(&read(".github/workflows/release.yml"));
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .arg("--manifest-path")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml"))
        .output()
        .expect("cargo metadata runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    // cargo metadata gives `publish = false` as an empty list.
    let mut publishing: Vec<&str> = packages
        .iter()
        .filter(|package| package["publish"] != json!([]))
        .map(|package| package["name"].as_str().unwrap())
        .collect();
    publishing.sort_unstable();
    let mut sorted: Vec<&str> = listed.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    assert_eq!(sorted, publishing, "the list is the workspace's crates");
    for (at, name) in listed.iter().enumerate() {
        let package = packages
            .iter()
            .find(|package| package["name"] == name.as_str())
            .unwrap();
        for dependency in package["dependencies"].as_array().unwrap() {
            let dependency_name = dependency["name"].as_str().unwrap();
            let in_workspace = dependency["path"].is_string();
            let packaged = dependency["kind"] != "dev" || dependency["req"] != "*";
            if in_workspace && packaged && dependency_name != name {
                assert!(
                    listed[..at].iter().any(|before| before == dependency_name),
                    "{name} depends on {dependency_name}, which the list does not publish before it: {listed:?}"
                );
            }
        }
    }
}
