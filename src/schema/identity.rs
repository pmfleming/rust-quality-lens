//! rust-analyzer identity resolution, cached under tool `semantic-identity`
//! and reused while its fingerprint (sources, analyzer and configuration) holds.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// The cached run: its fingerprint and resolution summary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct IdentityCache {
    pub(crate) cache_version: u64,
    pub(crate) fingerprint: String,
    /// The resolution summary as JSON.
    pub(crate) summary: String,
}

impl Table for IdentityCache {
    const NAME: &'static str = "identity_cache";
}

/// One reference rust-analyzer resolved (or failed to) in a source file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResolvedReference {
    pub(crate) path: String,
    pub(crate) raw_path: String,
    pub(crate) line: u64,
    pub(crate) column: u64,
    pub(crate) status: String,
    pub(crate) backend: String,
    pub(crate) target_path: Option<String>,
    pub(crate) target_module_id: Option<String>,
    pub(crate) target_module_key: Option<String>,
    pub(crate) symbol_identity: Option<String>,
}

impl Table for ResolvedReference {
    const NAME: &'static str = "resolved_reference";
}
