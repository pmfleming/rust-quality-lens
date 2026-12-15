//! Score tables: per-file and per-function hotspots, type health, module
//! dependency shape (locality and leverage), the architecture map that
//! combines them per module, and the components that explain each score.
//! Producers write them separately; the map, calibration, limits and run
//! history read them together.
use crate::store::Table;
use serde::{Deserialize, Serialize};

// Hotspots: per-file and per-function size, complexity and score.

/// One measured source file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModuleHotspot {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) line_count: usize,
    pub(crate) sloc: usize,
    pub(crate) cloc: usize,
    pub(crate) nom_fn: Option<usize>,
    pub(crate) function_count: Option<usize>,
    pub(crate) cyclomatic_sum: Option<usize>,
    pub(crate) cyclomatic_average: Option<f64>,
    pub(crate) cyclomatic_max: Option<usize>,
    pub(crate) cognitive_sum: Option<usize>,
    pub(crate) cognitive_average: Option<f64>,
    pub(crate) cognitive_max: Option<usize>,
    pub(crate) max_function_score: Option<f64>,
    pub(crate) p95_function_score: Option<f64>,
    pub(crate) mean_function_score: Option<f64>,
    /// Calibrated module score; null when syntax evidence is partial.
    pub(crate) score: Option<f64>,
    pub(crate) size_score: f64,
    pub(crate) risk_level: String,
    pub(crate) signals: String,
    pub(crate) complexity_density: Option<f64>,
    pub(crate) parse_status: String,
    pub(crate) syntax_backend: String,
    pub(crate) syntax_error_count: usize,
    /// `project`, `inline_tests` or `external_tests`: the file's class. A
    /// file that mixes project code and an inline test module is project code.
    pub(crate) code_class: String,
}

impl Table for ModuleHotspot {
    const NAME: &'static str = "module_hotspot";
}

/// One measured function.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FunctionHotspot {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) qualified_name: String,
    pub(crate) function_name: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) sloc: usize,
    pub(crate) cyclomatic_complexity: usize,
    pub(crate) cognitive_complexity: usize,
    pub(crate) branch_pressure: Option<usize>,
    pub(crate) path_pressure: Option<usize>,
    pub(crate) max_nesting_depth: Option<usize>,
    /// Calibrated function score; null for recovered (partial) syntax.
    pub(crate) score: Option<f64>,
    pub(crate) risk_level: String,
    /// Comma-separated signal labels.
    pub(crate) signals: String,
    pub(crate) syntax_backend: String,
    /// `project`, `inline_tests` or `external_tests`: the class of the
    /// function's lines.
    pub(crate) code_class: String,
}

impl Table for FunctionHotspot {
    const NAME: &'static str = "function_hotspot";
}

/// One additive contribution to a score. `subject` is a function's
/// qualified name or a module's path; `kind` is `function` or `module`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ScoreComponent {
    pub(crate) kind: String,
    pub(crate) path: String,
    pub(crate) subject: String,
    pub(crate) signal: String,
    pub(crate) raw: f64,
    pub(crate) contribution: f64,
}

impl Table for ScoreComponent {
    const NAME: &'static str = "score_component";
}

/// Halstead counts for a function (signature and body) or a whole file.
/// Absent rows mean the counts are unavailable, never zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Halstead {
    pub(crate) kind: String,
    pub(crate) path: String,
    pub(crate) subject: String,
    pub(crate) distinct_operators: usize,
    pub(crate) total_operators: usize,
    pub(crate) distinct_operands: usize,
    pub(crate) total_operands: usize,
    pub(crate) vocabulary: usize,
    pub(crate) length: usize,
    pub(crate) volume: f64,
    pub(crate) difficulty: Option<f64>,
    pub(crate) effort: Option<f64>,
    /// `project`, `inline_tests` or `external_tests`: the class of the
    /// function, or of the file for a `module` row.
    pub(crate) code_class: String,
}

impl Table for Halstead {
    const NAME: &'static str = "halstead";
}

impl Halstead {
    pub(crate) fn new(
        kind: &str,
        path: &str,
        subject: &str,
        code_class: &str,
        metrics: &crate::facts::HalsteadMetrics,
    ) -> Self {
        Self {
            code_class: code_class.into(),
            kind: kind.into(),
            path: path.into(),
            subject: subject.into(),
            distinct_operators: metrics.distinct_operators,
            total_operators: metrics.total_operators,
            distinct_operands: metrics.distinct_operands,
            total_operands: metrics.total_operands,
            vocabulary: metrics.vocabulary,
            length: metrics.length,
            volume: metrics.volume,
            difficulty: metrics.difficulty,
            effort: metrics.effort,
        }
    }
}

// Type health.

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

// Module dependency shape.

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

// Architecture map: module nodes, dependency edges and inputs.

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
