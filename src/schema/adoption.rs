//! Capability adoption (tool `adoption`).
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One RQL capability's state for this project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AdoptionCapability {
    pub(crate) capability: String,
    /// `fast` (every run) or `slow` (periodic).
    pub(crate) tier: String,
    pub(crate) applicable: bool,
    /// `enabled`, `fresh`, `aging`, `stale`, `never-run`, `unknown-age`,
    /// `missing`, `opted-out` or `not-applicable`.
    pub(crate) status: String,
    /// Why it does not apply, the opt-out reason, or how to enable it.
    pub(crate) detail: Option<String>,
    /// Rust lines changed since a slow check last ran.
    pub(crate) changed_lines: Option<u64>,
    pub(crate) changed_percent: Option<f64>,
    pub(crate) since_revision: Option<String>,
    /// What `enforce` does: `ok`, `warn` or `fail`.
    pub(crate) gate: String,
}

impl Table for AdoptionCapability {
    const NAME: &'static str = "adoption_capability";
}
