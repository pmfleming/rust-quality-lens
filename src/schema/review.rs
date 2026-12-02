//! Change review scope (tool `review`). The reviewed tools' rows for the
//! changed files are stored in their usual tables under `review:<tool>`.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One review run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReviewRun {
    pub(crate) changed_since: Option<String>,
    pub(crate) diff_file: Option<String>,
    /// Hash of the analysis configuration the finding IDs are comparable under.
    pub(crate) analysis_identity: String,
    /// Whether every reviewed tool and input was complete.
    pub(crate) snapshot_complete: bool,
    /// `observed`, `stale`, `partial` or `unavailable`.
    pub(crate) coverage_status: String,
    pub(crate) coverage_reason: Option<String>,
    pub(crate) changed_executable_lines: Option<u64>,
    pub(crate) changed_covered_lines: Option<u64>,
    pub(crate) changed_line_coverage_percent: Option<f64>,
}

impl Table for ReviewRun {
    const NAME: &'static str = "review_run";
}

/// A changed file; `measured` when it is an existing Rust source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReviewFile {
    pub(crate) path: String,
    pub(crate) measured: bool,
}

impl Table for ReviewFile {
    const NAME: &'static str = "review_file";
}

/// An added or changed line range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReviewChange {
    pub(crate) path: String,
    pub(crate) start_line: u64,
    pub(crate) end_line: u64,
}

impl Table for ReviewChange {
    const NAME: &'static str = "review_change";
}

/// A changed crate entrypoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReviewEntrypoint {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: String,
}

impl Table for ReviewEntrypoint {
    const NAME: &'static str = "review_entrypoint";
}

/// A finding present anywhere in the reviewed snapshot, for comparing runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReviewFindingId {
    pub(crate) finding_id: String,
}

impl Table for ReviewFindingId {
    const NAME: &'static str = "review_finding_id";
}
