//! Duplication and escape-hatch tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One group of similar code. `engine` is `token`, `ast`, `test-ast` or
/// `module-responsibility`; `hash` identifies the group within its engine (for
/// `token`, the normalized window that first formed it).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct CloneGroup {
    pub(crate) engine: String,
    pub(crate) hash: String,
    pub(crate) score: f64,
    pub(crate) instance_count: usize,
    pub(crate) file_count: usize,
    pub(crate) max_line_span: Option<usize>,
    pub(crate) token_count: Option<usize>,
    pub(crate) node_count: Option<usize>,
    pub(crate) signals: String,
    /// Module-responsibility signature (`module-responsibility` only).
    pub(crate) signature: Option<String>,
    pub(crate) target_kind: Option<String>,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: Option<bool>,
    pub(crate) max_public_api_count: Option<usize>,
    pub(crate) max_function_count: Option<usize>,
    /// `project`, `inline_tests` or `external_tests`: project code when any
    /// member is, otherwise the strictest class among its members.
    pub(crate) code_class: String,
}

impl Table for CloneGroup {
    const NAME: &'static str = "clone_group";
}

/// One member of a clone group.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct CloneInstance {
    pub(crate) engine: String,
    pub(crate) hash: String,
    pub(crate) path: String,
    pub(crate) start_line: Option<usize>,
    pub(crate) end_line: Option<usize>,
    pub(crate) name: Option<String>,
    pub(crate) qualified_name: Option<String>,
    pub(crate) module_path: Option<String>,
    pub(crate) module_key: Option<String>,
    pub(crate) node_count: Option<usize>,
    pub(crate) snippet: Option<String>,
    pub(crate) target_kind: Option<String>,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: Option<bool>,
    pub(crate) public_api_count: Option<usize>,
    pub(crate) function_count: Option<usize>,
    pub(crate) sloc: Option<usize>,
    pub(crate) type_shapes: Option<String>,
    pub(crate) impl_shapes: Option<String>,
    pub(crate) dependencies: Option<String>,
    /// `project`, `inline_tests` or `external_tests`: the class of the
    /// member's lines, or of its file when it has none.
    pub(crate) code_class: String,
}

impl Table for CloneInstance {
    const NAME: &'static str = "clone_instance";
}

/// Token-clone duplication over measured source lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CloneSummary {
    pub(crate) duplicated_line_count: usize,
    pub(crate) source_nonblank_line_count: usize,
    pub(crate) duplication_percent: f64,
    /// 3: token windows compare fields, methods, path segments and keys by
    /// name (`docs/measurement-upgrades.md`); 2 normalized every identifier.
    pub(crate) duplication_model_version: usize,
}

impl Table for CloneSummary {
    const NAME: &'static str = "clone_summary";
}

/// Token-clone duplication within one class of code: its nonblank lines in
/// token clones over its nonblank source lines. Each line takes the class of
/// the code it lies in, so the classes' counts add up to the summary's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CloneClassSummary {
    /// `project`, `inline_tests` or `external_tests`.
    pub(crate) code_class: String,
    pub(crate) duplicated_line_count: usize,
    pub(crate) source_nonblank_line_count: usize,
    pub(crate) duplication_percent: f64,
}

impl Table for CloneClassSummary {
    const NAME: &'static str = "clone_class_summary";
}

/// Escape-hatch totals for one source file with at least one escape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EscapeHatch {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) score: f64,
    pub(crate) total_count: usize,
    pub(crate) unsafe_count: usize,
    pub(crate) ffi_count: usize,
    pub(crate) global_mutability_count: usize,
    pub(crate) raw_memory_count: usize,
    pub(crate) deref_coercion_count: usize,
    pub(crate) glob_import_count: usize,
    pub(crate) container_ref_return_count: usize,
    pub(crate) layout_linkage_count: usize,
    pub(crate) clippy_suppression_count: usize,
    pub(crate) lint_suppression_count: usize,
    pub(crate) allow_attribute_count: usize,
    /// Comma-separated labelled counts.
    pub(crate) signals: String,
}

impl Table for EscapeHatch {
    const NAME: &'static str = "escape_hatch";
}

/// One counted escape kind in a file; `scoring` marks kinds in the score.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EscapeCount {
    pub(crate) path: String,
    pub(crate) kind: String,
    pub(crate) count: usize,
    pub(crate) scoring: bool,
}

impl Table for EscapeCount {
    const NAME: &'static str = "escape_count";
}

/// One located escape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EscapeLocation {
    pub(crate) path: String,
    pub(crate) kind: String,
    pub(crate) label: String,
    pub(crate) line: usize,
}

impl Table for EscapeLocation {
    const NAME: &'static str = "escape_location";
}
