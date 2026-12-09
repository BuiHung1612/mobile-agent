//! Benchmark harness for `mobipilot` (design D10, benchmark-harness spec).
//!
//! The harness runs series of iterations through [`adapter::Adapter`]s, one per
//! tool, and assembles a [`report::Report`]: per-primitive statistics with
//! warm-up iterations excluded, plus the provenance needed to tell whether two
//! runs are comparable. The same report renders as JSON and as a markdown
//! summary, so the two outputs cannot disagree.
//!
//! [`micro`] runs the host microbenchmarks (design D15) on a quiet host and
//! compares them with the committed baseline (design D16), or with another
//! ref built on the same host ([`micro::ab`]). [`ratio`] gives how many times
//! faster the tool under test was than each baseline in a run, the judgement
//! a CI runner's run takes in place of the gates.

pub mod adapter;
pub mod baseline;
pub mod cli;
pub mod end_state;
pub mod fake;
pub mod fixture;
pub mod flow;
pub mod gates;
pub mod handoff;
pub mod harness;
pub mod install;
pub mod markdown;
pub mod micro;
pub mod plan;
pub mod primitive;
pub mod process;
pub mod provenance;
pub mod ratio;
pub mod report;
pub mod scenario;
pub mod stats;
pub mod target;
pub mod trend;

pub mod check;
pub mod fake_devices;
pub mod tasks;
