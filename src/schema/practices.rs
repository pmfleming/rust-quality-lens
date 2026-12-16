//! Practice verification and API documentation tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Whether a configured API rule could be evaluated, and why not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiRuleCoverage {
    pub(crate) rule_id: String,
    pub(crate) counting_unit: Option<String>,
    pub(crate) evaluation_complete: bool,
    pub(crate) reason: Option<String>,
}

impl Table for ApiRuleCoverage {
    const NAME: &'static str = "api_rule_coverage";
}

/// Authored public documentation of one source file. Totals are null when
/// documentation scope is unknown; observed counts are always kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiDocumentation {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) is_crate_root: Option<bool>,
    pub(crate) crate_level_documentation: Option<bool>,
    pub(crate) public_item_count: Option<u64>,
    pub(crate) documented_public_item_count: Option<u64>,
    pub(crate) missing_documentation_count: Option<u64>,
    pub(crate) documentation_percent: Option<f64>,
    pub(crate) observed_public_item_count: Option<u64>,
    pub(crate) observed_documented_public_item_count: Option<u64>,
    pub(crate) signals: String,
    pub(crate) limitations: String,
}

impl Table for ApiDocumentation {
    const NAME: &'static str = "api_documentation";
}

/// One numeric metric reported by a practice check (for example a mutation
/// score or a flaky-test count), flattened as `group.name`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PracticeMetric {
    pub(crate) rule_id: String,
    pub(crate) name: String,
    pub(crate) value: f64,
}

impl Table for PracticeMetric {
    const NAME: &'static str = "practice_metric";
}

/// Totals of one verification run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PracticeSummary {
    pub(crate) check_count: u64,
    pub(crate) diagnostic_count: u64,
    pub(crate) passed: u64,
    pub(crate) failed_errors: u64,
    pub(crate) failed_warnings: u64,
    pub(crate) unavailable: u64,
    pub(crate) skipped: u64,
    pub(crate) conformant: bool,
    pub(crate) lint_profile: Option<String>,
}

impl Table for PracticeSummary {
    const NAME: &'static str = "practice_summary";
}

/// The lint profile a Clippy profile check selected, and its backend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LintSelection {
    pub(crate) rule_id: String,
    pub(crate) profile_id: String,
    pub(crate) profile_version: u64,
    pub(crate) registry_digest: String,
    pub(crate) target_selection: String,
    pub(crate) all_targets: bool,
    pub(crate) execution_attempted: bool,
    pub(crate) tested_backend_version_match: Option<bool>,
    pub(crate) clippy_version: Option<String>,
    pub(crate) rustc_version: Option<String>,
}

impl Table for LintSelection {
    const NAME: &'static str = "lint_selection";
}

/// One lint a profile enables, with the backend's observed default level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LintSelected {
    pub(crate) profile_id: String,
    pub(crate) name: String,
    pub(crate) requested_level: String,
    pub(crate) default_level_observed: Option<String>,
    pub(crate) local_override_possible: bool,
}

impl Table for LintSelected {
    const NAME: &'static str = "lint_selected";
}

/// One authored lint-level attribute that may locally override a profile.
/// Observations are not proof the attribute was active.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LintOverride {
    pub(crate) path: String,
    pub(crate) line: u64,
    /// Of the attribute, from 1, in Unicode code points.
    pub(crate) column: u64,
    pub(crate) level: String,
    /// Comma-separated lint names.
    pub(crate) lints: String,
    pub(crate) reason: Option<String>,
    pub(crate) conditional: bool,
}

impl Table for LintOverride {
    const NAME: &'static str = "lint_override";
}

/// Whether one file's authored documentation obligations were evaluable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiCoverageFile {
    pub(crate) path: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    /// `complete`, `incomplete` or `out-of-scope`.
    pub(crate) status: String,
    pub(crate) reason: Option<String>,
    pub(crate) test_scope: bool,
    pub(crate) hidden_ancestry: bool,
    pub(crate) ambiguous_mount: bool,
    pub(crate) cargo_root_count: usize,
    pub(crate) is_crate_root: Option<bool>,
    pub(crate) public_item_count: Option<u64>,
    pub(crate) documented_public_item_count: Option<u64>,
    pub(crate) missing_public_item_count: Option<u64>,
    pub(crate) missing_crate_documentation: Option<bool>,
}

impl Table for ApiCoverageFile {
    const NAME: &'static str = "api_coverage_file";
}
