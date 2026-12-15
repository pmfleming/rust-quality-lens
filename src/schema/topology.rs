//! Module dependency-shape tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Dependency locality of one module.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Locality {
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) path: String,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: bool,
    pub(crate) layer: String,
    /// Comma-separated identity backends of the module's dependency edges.
    pub(crate) dependency_identity_backends: String,
    pub(crate) outbound_dependencies: usize,
    pub(crate) inbound_dependencies: usize,
    pub(crate) locality_risk: f64,
    pub(crate) locality_score: f64,
    pub(crate) signals: String,
    /// `project`, `inline_tests` or `external_tests`: the module file's class.
    pub(crate) code_class: String,
}

impl Table for Locality {
    const NAME: &'static str = "locality";
}

/// Observed reuse of one module (leverage model v2) and the legacy pressure
/// complement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Leverage {
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) path: String,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: bool,
    pub(crate) layer: String,
    pub(crate) dependency_identity_backends: String,
    pub(crate) reach: usize,
    pub(crate) outbound_dependencies: usize,
    pub(crate) leverage_score: f64,
    pub(crate) leverage_model: String,
    pub(crate) public_surface: usize,
    pub(crate) implementation_lines: usize,
    pub(crate) pressure_score: f64,
    pub(crate) signals: String,
}

impl Table for Leverage {
    const NAME: &'static str = "leverage";
}
