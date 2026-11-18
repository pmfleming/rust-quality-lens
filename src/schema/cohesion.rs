//! Module cohesion, structural cohesion and Git maintenance tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Declaration diversity, dependency counts and change share of one file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModuleCohesion {
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) path: String,
    /// Syntactic declaration categories present, not inferred responsibilities.
    pub(crate) declaration_category_count: usize,
    pub(crate) responsibility_focus: f64,
    pub(crate) outbound_dependencies: usize,
    pub(crate) inbound_dependencies: usize,
    /// Null when Git history is unavailable.
    pub(crate) changed_lines: Option<u64>,
    pub(crate) change_share_percent: Option<f64>,
    pub(crate) change_entropy_contribution: Option<f64>,
}

impl Table for ModuleCohesion {
    const NAME: &'static str = "module_cohesion";
}

/// Change entropy over all measured files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CohesionSummary {
    pub(crate) module_count: usize,
    pub(crate) total_changed_lines: Option<u64>,
    pub(crate) change_entropy: Option<f64>,
    pub(crate) entropy_model_version: usize,
    pub(crate) history_error: Option<String>,
}

impl Table for CohesionSummary {
    const NAME: &'static str = "cohesion_summary";
}

/// Relationship cohesion of one locally declared struct's receiver methods.
/// Ratios are null when inapplicable or when relationships are incomplete.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TypeCohesion {
    pub(crate) path: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) qualified_type_name: String,
    pub(crate) receiver_method_count: usize,
    pub(crate) excluded_static_method_count: usize,
    pub(crate) excluded_trait_method_count: usize,
    pub(crate) possible_method_pairs: usize,
    pub(crate) observed_shared_field_pairs: usize,
    pub(crate) observed_connected_method_pairs: usize,
    pub(crate) field_sharing_percent: Option<f64>,
    pub(crate) connected_pair_percent: Option<f64>,
    pub(crate) component_count: Option<usize>,
    pub(crate) applicable: bool,
    pub(crate) not_applicable_reason: Option<String>,
    pub(crate) complete: bool,
    /// Semicolon-separated reasons the relationships are incomplete.
    pub(crate) limitations: String,
}

impl Table for TypeCohesion {
    const NAME: &'static str = "type_cohesion";
}

/// One receiver method in a structural cohesion group. `component` numbers
/// the connected method cluster within its type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TypeCohesionMethod {
    pub(crate) path: String,
    pub(crate) qualified_type_name: String,
    pub(crate) name: String,
    pub(crate) line: usize,
    pub(crate) component: usize,
    pub(crate) accessed_fields: String,
    pub(crate) receiver_calls: String,
    pub(crate) limitations: String,
}

impl Table for TypeCohesionMethod {
    const NAME: &'static str = "type_cohesion_method";
}

/// One bounded Git history window (`recent` or `previous`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MaintenanceWindow {
    pub(crate) window: String,
    pub(crate) head: Option<String>,
    pub(crate) start_timestamp: i64,
    pub(crate) end_timestamp: i64,
    pub(crate) days_per_window: u64,
    pub(crate) eligible_commits: usize,
    pub(crate) excluded_large_commits: usize,
    pub(crate) mean_modules_per_commit: Option<f64>,
    pub(crate) median_modules_per_commit: Option<f64>,
    pub(crate) max_modules_per_commit: Option<usize>,
}

impl Table for MaintenanceWindow {
    const NAME: &'static str = "maintenance_window";
}

/// Commit-touch ownership of one module in a window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModuleOwnership {
    pub(crate) window: String,
    pub(crate) module_id: String,
    pub(crate) commit_count: usize,
    pub(crate) contributor_count: usize,
    pub(crate) primary_author: Option<String>,
    pub(crate) largest_contributor_share_percent: Option<f64>,
    pub(crate) concentration_hhi: f64,
    pub(crate) contribution_entropy_bits: f64,
}

impl Table for ModuleOwnership {
    const NAME: &'static str = "module_ownership";
}

/// Commits by one author touching one module in a window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModuleAuthor {
    pub(crate) window: String,
    pub(crate) module_id: String,
    pub(crate) author: String,
    pub(crate) commits: usize,
}

impl Table for ModuleAuthor {
    const NAME: &'static str = "module_author";
}

/// Temporal coupling of two modules in a window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CoChange {
    pub(crate) window: String,
    pub(crate) module_a: String,
    pub(crate) module_b: String,
    pub(crate) cochange_commits: usize,
    pub(crate) support_percent: f64,
    pub(crate) b_given_a_percent: f64,
    pub(crate) a_given_b_percent: f64,
    pub(crate) lift: f64,
    pub(crate) observed_static_dependency: bool,
}

impl Table for CoChange {
    const NAME: &'static str = "co_change";
}

/// Whether a module's previous-window primary author is still active.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PreviousOwnerActivity {
    pub(crate) module_id: String,
    pub(crate) previous_primary_author: String,
    pub(crate) observed_in_recent_measured_history: bool,
    pub(crate) last_recent_commit_timestamp: Option<i64>,
}

impl Table for PreviousOwnerActivity {
    const NAME: &'static str = "previous_owner_activity";
}
