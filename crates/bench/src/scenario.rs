//! `scenario --ab OLD NEW`: the same scripted command list against two
//! mobipilot binaries, interleaved (old, new, old, new, ...), each binary with
//! a daemon of its own (a private `MOBIPILOT_SOCKET_DIR`), the wall time of
//! every step measured from outside the process.
//!
//! A scenario file is JSON:
//!
//! ```json
//! { "name": "launch-and-scroll",
//!   "steps": [
//!     { "name": "close", "argv": ["--device", "${DEVICE}", "close"] },
//!     { "name": "open",  "argv": ["--device", "${DEVICE}", "open", "${APP}", "--wait"],
//!       "needs": "open --wait",
//!       "old": ["--device", "${DEVICE}", "open", "${APP}"] },
//!     { "name": "scroll", "argv": ["scroll", "down"], "sleep_ms": 500 },
//!     { "name": "new-only", "argv": ["status"], "old": null } ] }
//! ```
//!
//! `argv` is what both binaries run; `old` or `new` replaces it for that side,
//! and `null` skips the step there. `needs` is `COMMAND FLAG`: a binary whose
//! `COMMAND --help` does not name FLAG skips a step that would run the shared
//! `argv` (an `old`/`new` replacement is taken to suit its binary). A skipped
//! step is reported with its reason, never counted as a failure. `${NAME}` in
//! an argument is a `--var NAME=VALUE`. `sleep_ms` waits after the step,
//! untimed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::process;
use crate::stats;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    #[serde(default)]
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub name: String,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    /// Absent: the shared `argv`; an array: this side's own; null: skipped.
    #[serde(default, deserialize_with = "some")]
    pub old: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "some")]
    pub new: Option<Option<Vec<String>>>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    pub sleep_ms: u64,
}

/// Tells `null` from an absent field.
fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Vec<String>>>, D::Error> {
    Option::<Vec<String>>::deserialize(d).map(Some)
}

impl Scenario {
    pub fn from_json(text: &str) -> Result<Scenario, String> {
        let scenario: Scenario =
            serde_json::from_str(text).map_err(|e| format!("invalid scenario: {e}"))?;
        if scenario.steps.is_empty() {
            return Err("invalid scenario: no steps".to_owned());
        }
        for step in &scenario.steps {
            let covered = step.argv.is_some() || (step.old.is_some() && step.new.is_some());
            if !covered {
                return Err(format!(
                    "invalid scenario: step {:?} has no argv, nor both old and new",
                    step.name
                ));
            }
        }
        Ok(scenario)
    }
}

/// Which binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Old,
    New,
}

impl Side {
    pub fn id(self) -> &'static str {
        match self {
            Side::Old => "old",
            Side::New => "new",
        }
    }
}

/// What one side does at one step.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    Run(Vec<String>),
    Skip(String),
}

/// `${NAME}` replaced from `vars`; an unknown name is an error.
fn substitute(word: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = word;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 2..];
        let end = tail
            .find('}')
            .ok_or_else(|| format!("unclosed ${{ in {word:?}"))?;
        let name = &tail[..end];
        let value = vars
            .get(name)
            .ok_or_else(|| format!("no value for ${{{name}}}; pass --var {name}=VALUE"))?;
        out.push_str(value);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The plan of `side` for `step`; `supports` says whether the side's binary
/// takes `COMMAND FLAG`.
pub fn plan(
    step: &Step,
    side: Side,
    vars: &BTreeMap<String, String>,
    supports: &mut dyn FnMut(&str) -> bool,
) -> Result<Plan, String> {
    let own = match side {
        Side::Old => &step.old,
        Side::New => &step.new,
    };
    let argv = match own {
        Some(None) => {
            return Ok(Plan::Skip(format!("no {} variant", side.id())));
        }
        Some(Some(argv)) => argv,
        None => {
            if let Some(needs) = &step.needs
                && !supports(needs)
            {
                return Ok(Plan::Skip(format!(
                    "{} binary does not support `{needs}`",
                    side.id()
                )));
            }
            step.argv.as_ref().expect("checked on parse")
        }
    };
    argv.iter()
        .map(|word| substitute(word, vars))
        .collect::<Result<_, _>>()
        .map(Plan::Run)
        .map_err(|e| format!("step {:?}: {e}", step.name))
}

/// One timed execution, or a skip.
#[derive(Debug, Clone)]
pub struct Sample {
    pub side: Side,
    pub run: u32,
    pub step: String,
    /// `None` when skipped.
    pub rc: Option<i32>,
    pub ms: f64,
    pub note: Option<String>,
}

pub struct Config {
    pub old: PathBuf,
    pub new: PathBuf,
    pub runs: u32,
    pub vars: BTreeMap<String, String>,
    pub step_timeout: Duration,
    /// A directory to put each side's socket directory in; short, for the
    /// platform's socket path limit.
    pub socket_root: PathBuf,
}

fn bin(config: &Config, side: Side) -> &Path {
    match side {
        Side::Old => &config.old,
        Side::New => &config.new,
    }
}

fn command(config: &Config, side: Side, args: &[String]) -> Command {
    let mut c = Command::new(bin(config, side));
    c.args(args).env(
        "MOBIPILOT_SOCKET_DIR",
        config.socket_root.join(format!("mp-ab-{}", side.id())),
    );
    c
}

/// Runs the scenario `config.runs` times per side, interleaved. Resolves every
/// step first, so a missing variable fails before anything runs.
pub fn run(scenario: &Scenario, config: &Config) -> Result<Vec<Sample>, String> {
    let mut support: BTreeMap<(Side, String), bool> = BTreeMap::new();
    let mut plans: Vec<(Side, Vec<Plan>)> = Vec::new();
    for side in [Side::Old, Side::New] {
        let mut row = Vec::new();
        for step in &scenario.steps {
            let mut supports = |needs: &str| {
                *support
                    .entry((side, needs.to_owned()))
                    .or_insert_with(|| probe(&mut command(config, side, &[]), needs, config))
            };
            row.push(plan(step, side, &config.vars, &mut supports)?);
        }
        plans.push((side, row));
    }
    let mut samples = Vec::new();
    for run in 1..=config.runs {
        for (side, row) in &plans {
            for (step, plan) in scenario.steps.iter().zip(row) {
                match plan {
                    Plan::Skip(note) => samples.push(Sample {
                        side: *side,
                        run,
                        step: step.name.clone(),
                        rc: None,
                        ms: 0.0,
                        note: Some(note.clone()),
                    }),
                    Plan::Run(argv) => {
                        let result =
                            process::run(&mut command(config, *side, argv), config.step_timeout);
                        let (rc, ms, note) = match result {
                            Ok(done) => (
                                done.status.code().unwrap_or(-1),
                                done.elapsed.as_secs_f64() * 1000.0,
                                None,
                            ),
                            // Never the tool's output, which can hold a screen.
                            Err(e) => (-1, config.step_timeout.as_secs_f64() * 1000.0, Some(e)),
                        };
                        samples.push(Sample {
                            side: *side,
                            run,
                            step: step.name.clone(),
                            rc: Some(rc),
                            ms,
                            note,
                        });
                    }
                }
                if step.sleep_ms > 0 {
                    std::thread::sleep(Duration::from_millis(step.sleep_ms));
                }
            }
            // Each run starts from no daemon of its own side, as run.sh did.
            let _ = process::run(
                &mut command(config, *side, &["shutdown".to_owned()]),
                Duration::from_secs(20),
            );
        }
    }
    Ok(samples)
}

/// Whether the binary's `COMMAND --help` names FLAG; `needs` is `COMMAND FLAG`.
fn probe(base: &mut Command, needs: &str, config: &Config) -> bool {
    let Some((cmd, flag)) = needs.split_once(' ') else {
        return false;
    };
    let mut c = Command::new(base.get_program());
    c.args([cmd, "--help"]);
    c.envs(base.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))));
    process::run(&mut c, config.step_timeout)
        .map(|done| format!("{}{}", done.stdout, done.stderr).contains(flag.trim()))
        .unwrap_or(false)
}

/// Statistics of one side's successful runs of one step.
#[derive(Debug, Clone, PartialEq)]
pub struct StepStats {
    pub n: u32,
    pub failures: u32,
    pub skipped: u32,
    /// Milliseconds of the successful runs; `None` without one.
    pub timing: Option<Timing>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Timing {
    pub median: f64,
    pub min: f64,
    pub p95: f64,
    pub max: f64,
}

pub fn step_stats(samples: &[Sample], side: Side, step: &str) -> StepStats {
    let mine: Vec<&Sample> = samples
        .iter()
        .filter(|s| s.side == side && s.step == step)
        .collect();
    let skipped = mine.iter().filter(|s| s.rc.is_none()).count() as u32;
    let failures = mine
        .iter()
        .filter(|s| s.rc.is_some_and(|rc| rc != 0))
        .count() as u32;
    let ok: Vec<u64> = mine
        .iter()
        .filter(|s| s.rc == Some(0))
        .map(|s| (s.ms * 1000.0).round() as u64)
        .collect();
    let timing = stats::summarize(&ok).map(|s| {
        let mut sorted = ok.clone();
        sorted.sort_unstable();
        // True median; the nearest-rank p50 would pick the lower middle.
        let mid = sorted.len() / 2;
        let median = if sorted.len().is_multiple_of(2) {
            (sorted[mid - 1] + sorted[mid]) as f64 / 2.0
        } else {
            sorted[mid] as f64
        };
        Timing {
            median: median / 1000.0,
            min: sorted[0] as f64 / 1000.0,
            p95: s.p95_us as f64 / 1000.0,
            max: s.max_us as f64 / 1000.0,
        }
    });
    StepStats {
        n: ok.len() as u32,
        failures,
        skipped,
        timing,
    }
}

fn cell(s: &StepStats) -> String {
    match &s.timing {
        Some(t) => format!(
            "{:>8.1} {:>8.1} {:>8.1} {:>8.1} {:>2}f",
            t.median, t.min, t.max, t.p95, s.failures
        ),
        None if s.skipped > 0 && s.failures == 0 => format!("{:>38}", "skipped"),
        None => format!("{:>35} {:>2}f", "no success", s.failures),
    }
}

/// The side-by-side table, milliseconds, with the new median over the old.
pub fn table(scenario: &Scenario, samples: &[Sample], runs: u32) -> String {
    let mut out = format!(
        "scenario {} ({runs} runs per binary, ms; columns: median min max p95 failures)\n{:<18}{:<41}{:<41}{}\n",
        scenario.name, "step", "old", "new", "new/old"
    );
    for step in &scenario.steps {
        let (o, n) = (
            step_stats(samples, Side::Old, &step.name),
            step_stats(samples, Side::New, &step.name),
        );
        let ratio = match (&o.timing, &n.timing) {
            (Some(o), Some(n)) if o.median > 0.0 => format!("{:.2}x", n.median / o.median),
            _ => "-".to_owned(),
        };
        out.push_str(&format!(
            "{:<18}{:<41}{:<41}{ratio}\n",
            step.name,
            cell(&o),
            cell(&n)
        ));
    }
    for s in samples.iter().filter(|s| s.run == 1 && s.note.is_some()) {
        out.push_str(&format!(
            "note: {} {}: {}\n",
            s.side.id(),
            s.step,
            s.note.as_deref().unwrap_or("")
        ));
    }
    out
}

/// One row per execution: `side,run,step,rc,ms`; a skipped step has rc
/// `skipped`.
pub fn csv(samples: &[Sample]) -> String {
    let mut out = "side,run,step,rc,ms\n".to_owned();
    for s in samples {
        let rc = s.rc.map_or("skipped".to_owned(), |rc| rc.to_string());
        out.push_str(&format!(
            "{},{},{},{rc},{:.0}\n",
            s.side.id(),
            s.run,
            s.step,
            s.ms
        ));
    }
    out
}

/// The micro baseline's benchmark entries (`id`, `median_ns`, `spread_ns`,
/// `samples`, null allocations) for every side and step that has a timing,
/// with `p95_ns` and `failures` added; ids are `scenario/NAME/SIDE/STEP`.
pub fn json(scenario: &Scenario, samples: &[Sample], runs: u32) -> Value {
    let mut benchmarks = Vec::new();
    for side in [Side::Old, Side::New] {
        for step in &scenario.steps {
            let s = step_stats(samples, side, &step.name);
            let Some(t) = &s.timing else { continue };
            let ns = |ms: f64| (ms * 1_000_000.0).round() as u64;
            benchmarks.push(json!({
                "id": format!("scenario/{}/{}/{}", scenario.name, side.id(), step.name),
                "median_ns": ns(t.median),
                "spread_ns": { "low": ns(t.min), "high": ns(t.max) },
                "p95_ns": ns(t.p95),
                "samples": s.n,
                "failures": s.failures,
                "allocations": null,
                "bytes_allocated": null,
            }));
        }
    }
    // The `metrics` map of baseline.json (lower is better), one key per
    // statistic, so the file can be read like a check report's.
    let mut metrics = serde_json::Map::new();
    for b in &benchmarks {
        for key in ["median_ns", "p95_ns", "failures"] {
            metrics.insert(
                format!("{}/{key}", b["id"].as_str().unwrap_or("")),
                b[key].clone(),
            );
        }
    }
    json!({
        "schema_version": 1,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "kind": "scenario-ab",
        "runs": runs,
        "tasks": [],
        "metrics": metrics,
        "benchmarks": benchmarks,
    })
}
