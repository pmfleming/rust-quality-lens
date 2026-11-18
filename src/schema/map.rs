//! Architecture map tables: module nodes, dependency edges and inputs.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One module with its architecture risk scores and the raw facts behind
/// them. Scores are null when a required input is unknown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MapNode {
    /// Graph identity (dependency edge endpoint).
    pub(crate) id: String,
    pub(crate) module_id: String,
    pub(crate) label: String,
    pub(crate) module_key: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) path: String,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: bool,
    pub(crate) layer: String,
    pub(crate) layer_color: String,
    pub(crate) sloc: usize,
    pub(crate) public_api_count: usize,
    pub(crate) outbound_dependencies: usize,
    pub(crate) inbound_dependencies: usize,
    pub(crate) layer_violation_count: usize,
    pub(crate) cycle_member: bool,
    pub(crate) maintainability_risk: Option<f64>,
    pub(crate) change_risk: Option<f64>,
    pub(crate) correctness_risk: Option<f64>,
    pub(crate) quality_risk: Option<f64>,
    pub(crate) architectural_risk: f64,
    pub(crate) total_score: Option<f64>,
    /// Comma-separated metrics whose inputs were unknown.
    pub(crate) unknown_metrics: String,
    pub(crate) complexity_score: Option<f64>,
    pub(crate) test_count: Option<usize>,
    pub(crate) failed_test_count: Option<usize>,
    pub(crate) unknown_test_count: Option<usize>,
    pub(crate) skipped_test_count: Option<usize>,
    pub(crate) line_coverage_percent: Option<f64>,
    pub(crate) locality_risk: Option<f64>,
    pub(crate) leverage_pressure: Option<f64>,
    pub(crate) churn: u64,
    pub(crate) commit_count: usize,
    pub(crate) contributor_count: usize,
    pub(crate) defect_commit_count: usize,
    pub(crate) cochange_count: usize,
}

impl Table for MapNode {
    const NAME: &'static str = "map_node";
}

/// A dependency or containment edge between map nodes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MapEdge {
    pub(crate) source: String,
    pub(crate) target: String,
    /// `dependency` or `containment`.
    pub(crate) kind: String,
    pub(crate) layer_violation: bool,
    /// Comma-separated identity backends (dependency edges).
    pub(crate) identity_backends: String,
    /// Comma-separated resolved symbol identities (dependency edges).
    pub(crate) symbol_identities: String,
}

impl Table for MapEdge {
    const NAME: &'static str = "map_edge";
}

/// Availability of one evidence input the map combined.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MapInput {
    pub(crate) name: String,
    pub(crate) status: String,
    pub(crate) required: bool,
    pub(crate) reason: Option<String>,
}

impl Table for MapInput {
    const NAME: &'static str = "map_input";
}
