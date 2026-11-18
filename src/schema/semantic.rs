//! Compiler-observed public API (rustdoc JSON or cargo-public-api) tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// The inventory as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiInventory {
    /// `rustdoc-json-v1`, `cargo-public-api` or empty when disabled.
    pub(crate) backend: String,
    /// `completed`, `partial`, `unavailable` or `disabled`.
    pub(crate) status: String,
    /// Only known when the inventory is complete.
    pub(crate) item_count: Option<u64>,
    pub(crate) observed_item_count: u64,
    pub(crate) context_count: u64,
    pub(crate) effective_target: Option<String>,
    /// `RUSTC_BOOTSTRAP` inherited from the caller; RQL never sets it.
    pub(crate) bootstrap_inherited: Option<String>,
    /// Newline-separated.
    pub(crate) failures: String,
    /// Newline-separated.
    pub(crate) limitations: String,
}

impl Table for ApiInventory {
    const NAME: &'static str = "api_inventory";
}

/// One library capture with its own Cargo compilation context.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiContext {
    /// Absent when the capture did not complete.
    pub(crate) context_id: Option<String>,
    pub(crate) package_name: String,
    pub(crate) package_version: String,
    pub(crate) target_name: String,
    /// `completed` or `unavailable`.
    pub(crate) status: String,
    pub(crate) reason: Option<String>,
    /// Comma-separated features Cargo actually compiled with.
    pub(crate) features: Option<String>,
    pub(crate) debug_assertions: Option<bool>,
    pub(crate) rustdoc_target: Option<String>,
    pub(crate) format_version: Option<u64>,
    pub(crate) private_target_directory: Option<String>,
    pub(crate) output_reused_after_failure: bool,
    pub(crate) output_digest: Option<String>,
    pub(crate) inventory_complete: Option<bool>,
    pub(crate) export_graph_complete: Option<bool>,
    pub(crate) dependency_joins_complete: Option<bool>,
    pub(crate) implementation_joins_complete: Option<bool>,
    /// Newline-separated.
    pub(crate) limitations: String,
}

impl Table for ApiContext {
    const NAME: &'static str = "api_context";
}

/// One reachable public definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiItem {
    pub(crate) backend: String,
    pub(crate) context_id: Option<String>,
    pub(crate) rustdoc_id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) kind: Option<String>,
    /// cargo-public-api's rendered signature.
    pub(crate) signature: Option<String>,
    /// Newline-separated `a::b::C` paths.
    pub(crate) export_paths: String,
    pub(crate) docs: Option<String>,
    pub(crate) standard_debug: Option<String>,
    pub(crate) origin: Option<String>,
    pub(crate) source_path: Option<String>,
    pub(crate) source_line: Option<u64>,
}

impl Table for ApiItem {
    const NAME: &'static str = "api_item";
}

/// One export-graph edge (reexport or attached member).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiExport {
    pub(crate) context_id: Option<String>,
    pub(crate) kind: String,
    pub(crate) source_id: Option<String>,
    pub(crate) target_id: Option<String>,
    pub(crate) path: String,
    pub(crate) is_glob: Option<bool>,
    pub(crate) reexport_docs: Option<String>,
}

impl Table for ApiExport {
    const NAME: &'static str = "api_export";
}

/// A crate the public API exposes, with how its package was identified.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiDependency {
    pub(crate) context_id: Option<String>,
    pub(crate) crate_id: u64,
    pub(crate) provenance: String,
    pub(crate) package_name: Option<String>,
    pub(crate) package_version: Option<String>,
    /// Newline-separated.
    pub(crate) referenced_paths: String,
}

impl Table for ApiDependency {
    const NAME: &'static str = "api_dependency";
}

/// How the public API references a dependency.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ApiRelationship {
    pub(crate) context_id: Option<String>,
    pub(crate) crate_id: u64,
    pub(crate) kind: String,
    pub(crate) component: Option<String>,
    /// The full observation as JSON.
    pub(crate) detail: String,
}

impl Table for ApiRelationship {
    const NAME: &'static str = "api_relationship";
}

/// rust-analyzer macro-expansion coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExpansionSummary {
    pub(crate) backend: String,
    pub(crate) analyzer_version: Option<String>,
    pub(crate) inventory_complete: bool,
    pub(crate) observed_sites: u64,
    pub(crate) expanded_sites: u64,
    pub(crate) response_complete: bool,
    pub(crate) semantic_inventory_complete: bool,
}

impl Table for ExpansionSummary {
    const NAME: &'static str = "expansion_summary";
}

/// One item or impl macro call site and its expansion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MacroExpansion {
    pub(crate) path: String,
    pub(crate) line: u64,
    pub(crate) column_utf16: u64,
    pub(crate) package_name: String,
    pub(crate) syntax_target: String,
    pub(crate) module_key: String,
    /// `item` or `impl`.
    pub(crate) kind: String,
    pub(crate) macro_path: String,
    /// `expanded`, `unavailable` or `disabled`.
    pub(crate) status: String,
    pub(crate) backend_macro: Option<String>,
    pub(crate) expanded_source: Option<String>,
    pub(crate) parsed: Option<bool>,
    pub(crate) reason: Option<String>,
}

impl Table for MacroExpansion {
    const NAME: &'static str = "macro_expansion";
}

/// A declaration observed in expanded text; byte ranges index `expanded_source`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct GeneratedDeclaration {
    pub(crate) path: String,
    pub(crate) line: u64,
    pub(crate) column_utf16: u64,
    pub(crate) kind: String,
    pub(crate) name: String,
    pub(crate) start_byte: u64,
    pub(crate) end_byte: u64,
    pub(crate) observed_field_count: Option<u64>,
}

impl Table for GeneratedDeclaration {
    const NAME: &'static str = "generated_declaration";
}
