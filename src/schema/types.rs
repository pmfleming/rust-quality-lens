//! Type-health tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One declared type with its implementation spread and structural risk.
/// `backend` is `syntax` (authored source) or `rustdoc-json` (after macro
/// expansion, derives and cfg(doc) selection).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TypeHealth {
    pub(crate) backend: String,
    pub(crate) type_name: String,
    pub(crate) qualified_name: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) kind: String,
    pub(crate) shape: String,
    pub(crate) field_count: usize,
    pub(crate) variant_count: usize,
    pub(crate) variant_field_count: usize,
    pub(crate) declaration_span: usize,
    /// Complete counts; null when the implementation inventory is partial.
    pub(crate) method_count: Option<usize>,
    pub(crate) impl_block_count: Option<usize>,
    pub(crate) impl_file_count: Option<usize>,
    /// Counts actually observed, even when not known to be complete.
    pub(crate) observed_method_count: usize,
    pub(crate) observed_impl_block_count: usize,
    pub(crate) observed_impl_file_count: usize,
    /// Comma-separated implementation file paths.
    pub(crate) impl_files: String,
    pub(crate) structural_risk: Option<f64>,
    pub(crate) structural_score: Option<f64>,
    pub(crate) signals: String,
}

impl Table for TypeHealth {
    const NAME: &'static str = "type_health";
}
