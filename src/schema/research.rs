//! Cross-project research results: score calibration and outcome validation.
//! Stored in the report directory's lens.db under `calibration` / `validation`.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One calibrated project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CalibrationProject {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) git_revision: Option<String>,
    pub(crate) rust_file_count: u64,
    pub(crate) function_count: u64,
    pub(crate) module_count: u64,
    pub(crate) source_nonblank_lines: u64,
    pub(crate) cargo_identity_percent: f64,
    pub(crate) unknown_module_count: u64,
    pub(crate) unknown_module_percent: f64,
    pub(crate) change_entropy: Option<f64>,
    pub(crate) identity_backend: String,
    pub(crate) identity_complete: bool,
    pub(crate) reference_count: u64,
    pub(crate) resolved_count: u64,
    pub(crate) local_definition_count: u64,
    pub(crate) unresolved_count: u64,
}

impl Table for CalibrationProject {
    const NAME: &'static str = "calibration_project";
}

/// Empirical distribution of one metric, for a project or pooled (`project` empty).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CalibrationDistribution {
    pub(crate) project: String,
    pub(crate) metric: String,
    pub(crate) count: u64,
    pub(crate) mean: f64,
    pub(crate) p50: f64,
    pub(crate) p75: f64,
    pub(crate) p90: f64,
    pub(crate) p95: f64,
    pub(crate) p99: f64,
    pub(crate) max: f64,
}

impl Table for CalibrationDistribution {
    const NAME: &'static str = "calibration_distribution";
}

/// Exploratory pooled triage bands; not defect probabilities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CalibrationThreshold {
    pub(crate) metric: String,
    pub(crate) watch_at_p90: f64,
    pub(crate) high_at_p95: f64,
    pub(crate) extreme_at_p99: f64,
}

impl Table for CalibrationThreshold {
    const NAME: &'static str = "calibration_threshold";
}

/// A project's highest-scoring function or module hotspot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CalibrationHotspot {
    pub(crate) project: String,
    /// `function` or `module`.
    pub(crate) kind: String,
    pub(crate) rank: u64,
    pub(crate) name: String,
    pub(crate) module_key: String,
    pub(crate) path: String,
    pub(crate) start_line: u64,
    pub(crate) score: f64,
}

impl Table for CalibrationHotspot {
    const NAME: &'static str = "calibration_hotspot";
}

/// Retrospective ranking association for one project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ValidationProject {
    pub(crate) name: String,
    pub(crate) path: String,
    /// `validated`, `missing-input`, `no-labels` or `no-scores`.
    pub(crate) status: String,
    pub(crate) include_inferred: bool,
    pub(crate) ranked_module_count: u64,
    pub(crate) labeled_outcome_module_count: u64,
    pub(crate) precision_at_10: Option<f64>,
    pub(crate) recall_at_10: Option<f64>,
    pub(crate) mean_percentile_rank: Option<f64>,
    pub(crate) top_quartile_lift: Option<f64>,
    pub(crate) scorable_outcome_modules: u64,
    pub(crate) top_10_hits: u64,
}

impl Table for ValidationProject {
    const NAME: &'static str = "validation_project";
}
