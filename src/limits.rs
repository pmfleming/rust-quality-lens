//! Metric limits. rqlens sets a standard for every project, and a project
//! may override any limit in `[limits]`. Projects are expected to tighten
//! their limits over time: a limit looser than the standard, or looser than
//! in the config's previous commit, is reported as softened.
//!
//! Test code is judged separately from project code, on a sliding scale:
//! every limit is evaluated once per class of code (`docs/limits.md`).
//! Project code fails `enforce` and `check --fail-on limits` beyond a strong
//! limit. Inline tests warn beyond the standard and fail only beyond their
//! own, looser value; external tests warn, and fail only on file size. Soft
//! limits only warn. Modules a project names as shared on purpose may count
//! as 100 in their class's mean locality; each one warns.
use crate::config::LensConfig;
use crate::evidence::Evidence;
use crate::facts::CodeClass;
use crate::util::round2;
use serde::Serialize;

mod config;
mod history;
mod lines;
mod measurements;
mod previous;
mod shared;
#[cfg(test)]
mod tests;
pub(crate) use config::{Config, config_schema};
use config::{Softening, softenings};
use measurements::{Measurements, Observation, Observed};
use shared::Acceptance;

/// Whether exceeding a limit can fail a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Strength {
    /// Fails `enforce` and `check --fail-on limits` where the class's value
    /// is exceeded; `verify` warns.
    Strong,
    /// Only warns.
    Soft,
}

/// Which side of the limit a measurement must stay on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Bound {
    /// Measurements must not exceed the limit.
    Max,
    /// Measurements must not fall below the limit.
    Min,
}

impl Bound {
    /// Whether `value` lies beyond `limit`.
    fn breached(self, value: f64, limit: f64) -> bool {
        match self {
            Self::Max => value > limit,
            Self::Min => value < limit,
        }
    }

    /// The stricter of two values.
    fn stricter(self, left: f64, right: f64) -> f64 {
        match self {
            Self::Max => left.min(right),
            Self::Min => left.max(right),
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Max => "at most",
            Self::Min => "at least",
        }
    }

    fn beyond(self) -> &'static str {
        match self {
            Self::Max => "above",
            Self::Min => "below",
        }
    }
}

/// What a limit measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Metric {
    FunctionScore,
    FunctionCyclomatic,
    FunctionCognitive,
    FunctionEffort,
    FileLines,
    Duplication,
    AstCloneGroups,
    MeanModuleLocality,
    ModuleLocality,
}

impl Metric {
    /// What one subject of a per-subject limit is called.
    fn subjects(self) -> &'static str {
        match self {
            Self::FunctionScore
            | Self::FunctionCyclomatic
            | Self::FunctionCognitive
            | Self::FunctionEffort => "functions",
            Self::FileLines => "files",
            Self::ModuleLocality => "modules",
            Self::Duplication | Self::AstCloneGroups | Self::MeanModuleLocality => "project",
        }
    }
}

/// One limit and its standard values.
pub(crate) struct Limit {
    pub(crate) id: &'static str,
    metric: Metric,
    pub(crate) bound: Bound,
    pub(crate) strength: Strength,
    /// The project-code standard.
    pub(crate) standard: f64,
    /// The inline-test and external-test standards: where those classes
    /// fail a gate on a strong limit (`None`: never), or warn on a soft one.
    tests: [Option<f64>; 2],
    /// The largest value a project may configure (percentages and scores).
    ceiling: Option<f64>,
    description: &'static str,
}

const fn limit(
    id: &'static str,
    (metric, bound, strength): (Metric, Bound, Strength),
    standard: f64,
    tests: [Option<f64>; 2],
    description: &'static str,
) -> Limit {
    let ceiling = match metric {
        Metric::Duplication | Metric::MeanModuleLocality | Metric::ModuleLocality => Some(100.0),
        _ => None,
    };
    Limit {
        id,
        metric,
        bound,
        strength,
        standard,
        tests,
        ceiling,
        description,
    }
}

/// Test classes block from 1.5 times the standard (inline) or never (external).
const fn scaled(inline: f64) -> [Option<f64>; 2] {
    [Some(inline), None]
}

/// Every class is held to the same value.
const fn same(value: f64) -> [Option<f64>; 2] {
    [Some(value), Some(value)]
}

/// Test classes warn and never block.
const WARN_ONLY: [Option<f64>; 2] = [None, None];

/// The rqlens standard, applied to every project unless it overrides a
/// limit.
pub(crate) const STANDARD: &[Limit] = &[
    limit(
        "max_function_hotspot_score",
        (Metric::FunctionScore, Bound::Max, Strength::Strong),
        70.0,
        scaled(105.0),
        "Calibrated hotspot score of each function.",
    ),
    limit(
        "max_function_cyclomatic_complexity",
        (Metric::FunctionCyclomatic, Bound::Max, Strength::Strong),
        20.0,
        scaled(30.0),
        "Cyclomatic complexity of each function.",
    ),
    limit(
        "max_function_cognitive_complexity",
        (Metric::FunctionCognitive, Bound::Max, Strength::Strong),
        11.0,
        scaled(16.0),
        "Cognitive complexity of each function.",
    ),
    limit(
        "max_function_halstead_effort",
        (Metric::FunctionEffort, Bound::Max, Strength::Strong),
        100_000.0,
        scaled(150_000.0),
        "Halstead effort of each function.",
    ),
    limit(
        "soft_max_function_halstead_effort",
        (Metric::FunctionEffort, Bound::Max, Strength::Soft),
        50_000.0,
        same(50_000.0),
        "Halstead effort of each function; warns only.",
    ),
    limit(
        "max_file_source_lines",
        (Metric::FileLines, Bound::Max, Strength::Strong),
        1000.0,
        same(1000.0),
        "Nonblank source lines of each measured Rust file. Exceeding it needs a strong reason, recorded by raising the limit, which warns.",
    ),
    limit(
        "soft_max_file_source_lines",
        (Metric::FileLines, Bound::Max, Strength::Soft),
        600.0,
        same(600.0),
        "Nonblank source lines of each measured Rust file; warns only. Below the strong limit, locality decides whether to split.",
    ),
    limit(
        "max_duplication_percent",
        (Metric::Duplication, Bound::Max, Strength::Strong),
        16.14,
        WARN_ONLY,
        "Share of nonblank source lines in token clones.",
    ),
    limit(
        "max_ast_clone_groups",
        (Metric::AstCloneGroups, Bound::Max, Strength::Strong),
        0.0,
        WARN_ONLY,
        "Number of syntax-tree clone groups.",
    ),
    limit(
        "min_mean_module_locality_score",
        (Metric::MeanModuleLocality, Bound::Min, Strength::Strong),
        97.0,
        WARN_ONLY,
        "Mean dependency locality score of all modules.",
    ),
    limit(
        "soft_min_module_locality_score",
        (Metric::ModuleLocality, Bound::Min, Strength::Soft),
        97.0,
        same(97.0),
        "Dependency locality score of each module; warns only.",
    ),
];

impl Limit {
    /// The class's standard value; `None` when the class never fails a gate
    /// on this limit by default.
    pub(crate) fn standard_for(&self, class: CodeClass) -> Option<f64> {
        match class {
            CodeClass::Project => Some(self.standard),
            CodeClass::InlineTests => self.tests[0],
            CodeClass::ExternalTests => self.tests[1],
        }
    }

    /// Where subjects of `class` are reported, and where they fail a gate,
    /// when `value` applies to the class. Test classes always warn beyond
    /// the standard of a strong limit.
    fn thresholds(&self, class: CodeClass, value: Option<f64>) -> (f64, Option<f64>) {
        let applies = value.unwrap_or(self.standard);
        match self.strength {
            Strength::Soft => (applies, None),
            Strength::Strong if class == CodeClass::Project => (applies, Some(applies)),
            Strength::Strong => {
                let warning = value.map_or(self.standard, |value| {
                    self.bound.stricter(value, self.standard)
                });
                (warning, value)
            }
        }
    }
}

fn find(id: &str) -> Option<&'static Limit> {
    STANDARD.iter().find(|limit| limit.id == id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Passed,
    Exceeded,
    /// The evidence needed is missing or stale.
    Incomplete,
}

/// A subject beyond its limit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Violation {
    pub(crate) subject: String,
    pub(crate) value: f64,
    /// Whether it lies beyond the value that fails a gate.
    pub(crate) blocks: bool,
}

/// One limit judged for one class of code against the current evidence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Evaluation {
    pub(crate) limit: &'static str,
    /// The class of code judged.
    pub(crate) class: CodeClass,
    pub(crate) strength: Strength,
    pub(crate) bound: Bound,
    /// The class's standard; `None` when it never fails a gate by default.
    pub(crate) standard: Option<f64>,
    /// The project's override for the class, if any.
    pub(crate) configured: Option<f64>,
    /// The value that applies to the class; `None` when it never fails a
    /// gate.
    pub(crate) value: Option<f64>,
    /// Subjects beyond it are reported.
    pub(crate) warning_value: f64,
    /// Subjects beyond it fail `enforce` and `check --fail-on limits`;
    /// `None` when none do.
    pub(crate) blocking_value: Option<f64>,
    pub(crate) status: Status,
    /// The worst subject's value, or the class's value.
    pub(crate) observed: Option<f64>,
    /// Subjects beyond `warning_value`, worst first.
    pub(crate) violations: Vec<Violation>,
    /// How many of the violations fail a gate.
    pub(crate) blocking: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    /// The measured and the judged mean, when accepted shared modules
    /// raised the mean locality judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) relief: Option<Relief>,
    #[serde(skip)]
    subjects: &'static str,
}

impl Evaluation {
    /// Whether it fails `enforce` and `check --fail-on limits`: a subject
    /// beyond the blocking value, or evidence too incomplete to tell.
    pub(crate) fn blocks(&self) -> bool {
        self.blocking_value.is_some() && (self.blocking > 0 || self.status == Status::Incomplete)
    }
}

/// A class's mean locality with its accepted shared modules counted as 100.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Relief {
    /// The mean of the measured scores.
    pub(crate) measured: f64,
    /// The mean the limit was judged on.
    pub(crate) judged: f64,
    /// Modules whose acceptance applied.
    pub(crate) accepted: usize,
    /// The points their scores fell short of 100, together.
    pub(crate) excused: f64,
}

/// Subjects of one limit and class beyond it, for the report's summary.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Summary {
    pub(crate) limit: &'static str,
    pub(crate) class: CodeClass,
    pub(crate) count: usize,
    pub(crate) worst: Option<Violation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

/// Every limit's evaluation per class, what blocks and what only warns, and
/// every softened limit and judged shared module.
#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub(crate) evaluations: Vec<Evaluation>,
    /// Limits and classes that fail `enforce` and `check --fail-on limits`:
    /// their subjects beyond the blocking value, or why they could not be
    /// judged.
    pub(crate) blocking: Vec<Summary>,
    /// Limits and classes with subjects beyond the warning value only.
    pub(crate) warning: Vec<Summary>,
    pub(crate) softened: Vec<Softening>,
    pub(crate) previous_commit: previous::Comparison,
    /// `[[limits.shared_modules]]`, each judged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shared_modules: Vec<Acceptance>,
}

impl Report {
    fn new(
        evaluations: Vec<Evaluation>,
        softened: Vec<Softening>,
        previous_commit: previous::Comparison,
    ) -> Self {
        let summary = |evaluation: &Evaluation, blocks: bool| {
            let mut beyond = evaluation.violations.iter();
            let count = beyond.clone().filter(|row| row.blocks == blocks).count();
            Summary {
                limit: evaluation.limit,
                class: evaluation.class,
                count,
                worst: beyond.find(|row| row.blocks == blocks).cloned(),
                reason: evaluation.reason.clone().filter(|_| blocks && count == 0),
            }
        };
        let blocking = evaluations.iter().filter(|evaluation| evaluation.blocks());
        let warning = evaluations.iter().filter(|evaluation| {
            let warns = evaluation.violations.iter();
            warns.clone().any(|violation| !violation.blocks)
        });
        Self {
            blocking: blocking.map(|row| summary(row, true)).collect(),
            warning: warning.map(|row| summary(row, false)).collect(),
            evaluations,
            softened,
            previous_commit,
            shared_modules: Vec::new(),
        }
    }

    /// Whether a limit fails `enforce` and `check --fail-on limits`.
    pub(crate) fn failed(&self) -> bool {
        !self.blocking.is_empty()
    }
}

/// Judges the project's shared modules and every limit per class against
/// current evidence, compares the project's limits with the standard and
/// with the config's previous commit, and records the results in run
/// history.
pub(crate) fn evaluate(config: &LensConfig, evidence: &Evidence) -> Report {
    let mut measurements = Measurements::load(evidence);
    let shared_modules = shared::judge(&config.limits, &measurements.modules());
    measurements.accept(shared::applied(&shared_modules));
    let evaluations = STANDARD
        .iter()
        .flat_map(|limit| CodeClass::ALL.map(|class| (limit, class)))
        .map(|(limit, class)| {
            let observation = measurements.observe(limit.metric, class, &config.project_root);
            let mut evaluation = judge(limit, class, &config.limits, observation);
            if limit.metric == Metric::MeanModuleLocality {
                evaluation.relief = measurements.relief(class);
            }
            evaluation
        })
        .collect();
    let previous_commit = previous::compare(config.config_file.as_deref());
    let softened = softenings(&config.limits, previous_commit.limits.as_ref());
    let report = Report {
        shared_modules,
        ..Report::new(evaluations, softened, previous_commit)
    };
    history::record(config, &report);
    report
}

/// An evaluation of `limit` for `class` with nothing judged yet.
fn unjudged(limit: &'static Limit, class: CodeClass, config: &Config) -> Evaluation {
    let value = config.effective(class, limit);
    let (warning_value, blocking_value) = limit.thresholds(class, value);
    Evaluation {
        limit: limit.id,
        class,
        strength: limit.strength,
        bound: limit.bound,
        standard: limit.standard_for(class),
        configured: config.configured(class, limit.id),
        value,
        warning_value,
        blocking_value,
        status: Status::Passed,
        observed: None,
        violations: Vec::new(),
        blocking: 0,
        reason: None,
        relief: None,
        subjects: limit.metric.subjects(),
    }
}

fn judge(
    limit: &'static Limit,
    class: CodeClass,
    config: &Config,
    observation: Observation,
) -> Evaluation {
    let mut evaluation = unjudged(limit, class, config);
    let (observed, note) = match observation {
        Ok(observation) => observation,
        Err(reason) => {
            evaluation.status = Status::Incomplete;
            evaluation.reason = Some(reason);
            return evaluation;
        }
    };
    evaluation.reason = note;
    let mut values = match observed {
        Observed::Each(values) => values,
        Observed::Project(Some(observed)) => vec![(class.as_str().to_string(), observed)],
        // A project without tests of a class has nothing to judge there.
        Observed::Project(None) if class != CodeClass::Project => {
            evaluation.reason = Some(format!("no {} were measured", class.label()));
            return evaluation;
        }
        Observed::Project(None) => {
            evaluation.status = Status::Incomplete;
            evaluation.reason = Some("nothing was measured".into());
            return evaluation;
        }
    };
    // Worst first: largest for a maximum, smallest for a minimum.
    values.sort_by(|(a_subject, a), (b_subject, b)| {
        let order = a.total_cmp(b);
        let order = if limit.bound == Bound::Max {
            order.reverse()
        } else {
            order
        };
        order.then_with(|| a_subject.cmp(b_subject))
    });
    evaluation.observed = values.first().map(|(_, observed)| round2(*observed));
    let (warning, blocking) = (evaluation.warning_value, evaluation.blocking_value);
    evaluation.violations = values
        .into_iter()
        .filter(|(_, observed)| limit.bound.breached(*observed, warning))
        .map(|(subject, observed)| Violation {
            subject,
            value: round2(observed),
            blocks: blocking.is_some_and(|blocking| limit.bound.breached(observed, blocking)),
        })
        .collect();
    evaluation.blocking = evaluation
        .violations
        .iter()
        .filter(|row| row.blocks)
        .count();
    if !evaluation.violations.is_empty() {
        evaluation.status = Status::Exceeded;
    }
    evaluation
}
