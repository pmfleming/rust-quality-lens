//! Coverage tables from cargo-llvm-cov.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One coverage metric (`lines`, `regions`, `functions` or `branches`) for a
/// project file, or for the whole run when `path` is null.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CoverageMetric {
    pub(crate) path: Option<String>,
    pub(crate) module_key: Option<String>,
    pub(crate) module_id: Option<String>,
    pub(crate) package_name: Option<String>,
    pub(crate) target_name: Option<String>,
    pub(crate) metric: String,
    pub(crate) count: u64,
    pub(crate) covered: u64,
    /// Null when the metric is unavailable (for example no branch data).
    pub(crate) percent: Option<f64>,
    pub(crate) available: bool,
}

impl Table for CoverageMetric {
    const NAME: &'static str = "coverage_metric";
}

/// Whether an executable line of a project file ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CoverageLine {
    pub(crate) path: String,
    pub(crate) line: u64,
    pub(crate) covered: bool,
}

impl Table for CoverageLine {
    const NAME: &'static str = "coverage_line";
}

/// How `coverage_line` rows were derived from the coverage tool's segments;
/// coverage publications record it, and readers accept only this model.
pub(crate) const LINE_MODEL: &str = "llvm-segments-v2";

/// CRAP risk for one function from its complexity and fresh line coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunctionRisk {
    pub(crate) qualified_name: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) cyclomatic_complexity: usize,
    pub(crate) cognitive_complexity: usize,
    /// Executable lines from `start_line` to `end_line`, except lines of
    /// items declared in the body, which count for those items.
    pub(crate) executable_lines: usize,
    /// Covered lines among `executable_lines`.
    pub(crate) covered_lines: usize,
    /// Null without fresh coverage for the function's lines.
    pub(crate) coverage_percent: Option<f64>,
    /// `CC^2 * (1 - coverage)^3 + CC`; null without coverage.
    pub(crate) crap: Option<f64>,
    pub(crate) risk_level: String,
}

impl Table for FunctionRisk {
    const NAME: &'static str = "function_risk";
}
