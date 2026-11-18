//! Side evidence: benchmarks, production telemetry, repository outcomes and
//! imported external reports.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One `cargo bench` collection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BenchmarkRun {
    /// False when existing estimates were reused (`--no-run`).
    pub(crate) executed: bool,
    pub(crate) command_status: Option<String>,
    pub(crate) benchmark_count: u64,
    pub(crate) os: String,
    pub(crate) arch: String,
    pub(crate) host: Option<String>,
}

impl Table for BenchmarkRun {
    const NAME: &'static str = "benchmark_run";
}

/// One Criterion estimate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Benchmark {
    pub(crate) id: String,
    pub(crate) estimate_nanoseconds: f64,
    pub(crate) engine: String,
    pub(crate) source: String,
    pub(crate) samples: Option<u64>,
    pub(crate) confidence_level: Option<f64>,
    pub(crate) lower_bound: Option<f64>,
    pub(crate) upper_bound: Option<f64>,
}

impl Table for Benchmark {
    const NAME: &'static str = "benchmark";
}

/// The imported telemetry observation window; rechecked for age when used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TelemetryWindow {
    pub(crate) input_path: String,
    pub(crate) input_digest: String,
    pub(crate) window_start: Option<String>,
    pub(crate) window_end: String,
    pub(crate) age_hours: u64,
    pub(crate) max_age_hours: u64,
}

impl Table for TelemetryWindow {
    const NAME: &'static str = "telemetry_window";
}

/// One normalised production signal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OperationalSignal {
    pub(crate) signal_id: String,
    pub(crate) kind: String,
    /// `healthy`, `breached` or `unknown`.
    pub(crate) status: String,
    pub(crate) value: f64,
    pub(crate) unit: Option<String>,
    pub(crate) threshold: Option<f64>,
    /// Comma-separated module keys.
    pub(crate) modules: String,
    pub(crate) service: Option<String>,
    pub(crate) source: String,
}

impl Table for OperationalSignal {
    const NAME: &'static str = "operational_signal";
}

/// A defect, revert or security outcome, inferred from history or labelled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RepositoryOutcome {
    pub(crate) commit: String,
    pub(crate) timestamp: Option<String>,
    pub(crate) kind: String,
    pub(crate) subject: Option<String>,
    /// Newline-separated.
    pub(crate) paths: String,
    /// Newline-separated module keys.
    pub(crate) modules: String,
    /// `repository-inferred` or `reviewed-label`.
    pub(crate) evidence_class: String,
    pub(crate) source: Option<String>,
}

impl Table for RepositoryOutcome {
    const NAME: &'static str = "repository_outcome";
}

/// One imported external report; its findings are `finding` rows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExternalReport {
    pub(crate) adapter: String,
    pub(crate) producer_name: String,
    pub(crate) producer_version: String,
    /// `completed`, `failed`, `partial` or `unavailable`.
    pub(crate) status: String,
    pub(crate) source_file: String,
    /// The report's scope object as JSON.
    pub(crate) scope: String,
}

impl Table for ExternalReport {
    const NAME: &'static str = "external_report";
}

/// One metric an external report carried, kept as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExternalMetric {
    pub(crate) adapter: String,
    pub(crate) detail: String,
}

impl Table for ExternalMetric {
    const NAME: &'static str = "external_metric";
}
