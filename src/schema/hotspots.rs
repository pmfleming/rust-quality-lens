//! Hotspot tables: per-file and per-function size, complexity and score.
use crate::store::Table;
use serde::{Deserialize, Serialize};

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
