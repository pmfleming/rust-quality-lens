//! Metric limits. rqlens sets a standard for every project, and a project
//! may override any limit in `[limits]`. Projects are expected to tighten
//! their limits over time: a limit looser than the standard, or looser than
//! in the config's previous commit, is reported as softened. Strong limits
//! fail `enforce` and `check --fail-on limits`; soft limits only warn.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

use crate::config::LensConfig;
use crate::contracts::InputStatus;
use crate::evidence::Evidence;
use crate::schema::{CloneGroup, CloneSummary, FunctionHotspot, Halstead, Locality, ModuleHotspot};
use crate::store::Table;
use crate::util::{project_relative_path, round2};

mod previous;
#[cfg(test)]
mod tests;

/// Whether exceeding a limit can fail a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Strength {
    /// Fails `enforce` and `check --fail-on limits`; `verify` warns.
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

    fn words(self) -> &'static str {
        match self {
            Self::Max => "at most",
            Self::Min => "at least",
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

/// One limit and its standard value.
pub(crate) struct Limit {
    pub(crate) id: &'static str,
    metric: Metric,
    pub(crate) bound: Bound,
    pub(crate) strength: Strength,
    pub(crate) standard: f64,
    /// The largest value a project may configure (percentages and scores).
    ceiling: Option<f64>,
    description: &'static str,
}

const fn limit(
    id: &'static str,
    metric: Metric,
    bound: Bound,
    strength: Strength,
    standard: f64,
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
        ceiling,
        description,
    }
}

/// The rqlens standard, applied to every project unless it overrides a
/// limit.
pub(crate) const STANDARD: &[Limit] = &[
    limit(
        "max_function_hotspot_score",
        Metric::FunctionScore,
        Bound::Max,
        Strength::Strong,
        70.0,
        "Calibrated hotspot score of each function.",
    ),
    limit(
        "max_function_cyclomatic_complexity",
        Metric::FunctionCyclomatic,
        Bound::Max,
        Strength::Strong,
        20.0,
        "Cyclomatic complexity of each function.",
    ),
    limit(
        "max_function_cognitive_complexity",
        Metric::FunctionCognitive,
        Bound::Max,
        Strength::Strong,
        11.0,
        "Cognitive complexity of each function.",
    ),
    limit(
        "max_function_halstead_effort",
        Metric::FunctionEffort,
        Bound::Max,
        Strength::Strong,
        100_000.0,
        "Halstead effort of each function.",
    ),
    limit(
        "soft_max_function_halstead_effort",
        Metric::FunctionEffort,
        Bound::Max,
        Strength::Soft,
        50_000.0,
        "Halstead effort of each function; warns only.",
    ),
    limit(
        "max_file_source_lines",
        Metric::FileLines,
        Bound::Max,
        Strength::Strong,
        1000.0,
        "Nonblank source lines of each measured Rust file. Exceeding it needs a strong reason, recorded by raising the limit, which warns.",
    ),
    limit(
        "soft_max_file_source_lines",
        Metric::FileLines,
        Bound::Max,
        Strength::Soft,
        600.0,
        "Nonblank source lines of each measured Rust file; warns only. Below the strong limit, locality decides whether to split.",
    ),
    limit(
        "max_duplication_percent",
        Metric::Duplication,
        Bound::Max,
        Strength::Strong,
        16.14,
        "Share of nonblank source lines in token clones.",
    ),
    limit(
        "max_ast_clone_groups",
        Metric::AstCloneGroups,
        Bound::Max,
        Strength::Strong,
        0.0,
        "Number of syntax-tree clone groups.",
    ),
    limit(
        "min_mean_module_locality_score",
        Metric::MeanModuleLocality,
        Bound::Min,
        Strength::Strong,
        97.0,
        "Mean dependency locality score of all modules.",
    ),
    limit(
        "soft_min_module_locality_score",
        Metric::ModuleLocality,
        Bound::Min,
        Strength::Soft,
        97.0,
        "Dependency locality score of each module; warns only.",
    ),
];

fn find(id: &str) -> Option<&'static Limit> {
    STANDARD.iter().find(|limit| limit.id == id)
}

/// Whether `value` is a looser setting of `limit` than `than`.
fn softer(limit: &Limit, value: f64, than: f64) -> bool {
    limit.bound.breached(value, than)
}

/// `[limits]`: the project's values for standard limits it overrides.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(transparent)]
pub(crate) struct Config(BTreeMap<String, f64>);

impl Config {
    pub(crate) fn validate(&self) -> Result<()> {
        for (id, value) in &self.0 {
            let Some(limit) = find(id) else {
                let known = STANDARD.iter().map(|limit| limit.id).collect::<Vec<_>>();
                bail!(
                    "unknown limit limits.{id}; expected one of {}",
                    known.join(", ")
                );
            };
            if !value.is_finite()
                || *value < 0.0
                || limit.ceiling.is_some_and(|ceiling| *value > ceiling)
            {
                bail!(
                    "limits.{id} must be a number from 0 to {}",
                    limit.ceiling.unwrap_or(f64::MAX)
                );
            }
        }
        Ok(())
    }

    /// The value that applies to `limit`: the project's, or the standard.
    fn effective(&self, limit: &Limit) -> f64 {
        self.0.get(limit.id).copied().unwrap_or(limit.standard)
    }
}

pub(crate) fn config_schema() -> Value {
    let properties = STANDARD
        .iter()
        .map(|limit| {
            let mut schema = json!({
                "type": "number", "minimum": 0, "default": limit.standard,
                "description": format!(
                    "{} {} limit, {} the value. Setting it looser than the default warns.",
                    limit.description,
                    match limit.strength { Strength::Strong => "Strong", Strength::Soft => "Soft" },
                    limit.bound.words()
                ),
            });
            if let Some(ceiling) = limit.ceiling {
                schema["maximum"] = json!(ceiling);
            }
            (limit.id.to_string(), schema)
        })
        .collect::<serde_json::Map<_, _>>();
    json!({
        "type": "object", "additionalProperties": false, "properties": properties,
        "description": "Overrides of the rqlens standard metric limits. Projects should tighten them over time; a limit looser than the standard or than in the config's previous commit is reported as softened."
    })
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
}

/// One limit judged against the current evidence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Evaluation {
    pub(crate) limit: &'static str,
    pub(crate) strength: Strength,
    pub(crate) bound: Bound,
    pub(crate) standard: f64,
    /// The project's override, if any.
    pub(crate) configured: Option<f64>,
    /// The value that applies.
    pub(crate) value: f64,
    pub(crate) status: Status,
    /// The worst subject's value, or the project's value.
    pub(crate) observed: Option<f64>,
    /// Subjects beyond the limit, worst first.
    pub(crate) violations: Vec<Violation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    #[serde(skip)]
    subjects: &'static str,
}

/// A limit the project set looser than the standard or than before.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Softening {
    pub(crate) limit: &'static str,
    pub(crate) value: f64,
    pub(crate) standard: f64,
    /// The limit's value in the config's previous commit, when known.
    pub(crate) previous: Option<f64>,
    /// `standard` and/or `previous-commit`.
    pub(crate) softer_than: Vec<&'static str>,
}

/// Every limit's evaluation and every softened limit.
#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub(crate) evaluations: Vec<Evaluation>,
    pub(crate) softened: Vec<Softening>,
    pub(crate) previous_commit: previous::Comparison,
}

impl Report {
    /// Whether a strong limit is exceeded or could not be judged.
    pub(crate) fn failed(&self) -> bool {
        self.evaluations.iter().any(|evaluation| {
            evaluation.strength == Strength::Strong && evaluation.status != Status::Passed
        })
    }

    /// One line per exceeded limit, per softened limit, and per reason some
    /// limits could not be judged.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut lines = self
            .evaluations
            .iter()
            .filter(|evaluation| evaluation.status == Status::Exceeded)
            .map(exceeded_line)
            .collect::<Vec<_>>();
        let mut unjudged = BTreeMap::<&str, Vec<&str>>::new();
        for evaluation in &self.evaluations {
            if evaluation.status == Status::Incomplete {
                let reason = evaluation
                    .reason
                    .as_deref()
                    .unwrap_or("evidence unavailable");
                unjudged.entry(reason).or_default().push(evaluation.limit);
            }
        }
        lines.extend(unjudged.into_iter().map(|(reason, limits)| {
            format!("limits: {} not evaluated: {reason}", limits.join(", "))
        }));
        lines.extend(
            self.softened
                .iter()
                .map(|softening| self.softened_line(softening)),
        );
        lines
    }

    fn softened_line(&self, softening: &Softening) -> String {
        let mut than = Vec::new();
        if softening.softer_than.contains(&"standard") {
            than.push(format!("the standard {}", softening.standard));
        }
        if let (true, Some(previous)) = (
            softening.softer_than.contains(&"previous-commit"),
            softening.previous,
        ) {
            let revision = self
                .previous_commit
                .revision
                .as_deref()
                .unwrap_or("the previous commit");
            than.push(format!("{previous} at {revision}"));
        }
        format!(
            "limits: {} softened to {}, looser than {}",
            softening.limit,
            softening.value,
            than.join(" and ")
        )
    }
}

fn exceeded_line(evaluation: &Evaluation) -> String {
    let head = format!(
        "limits: {} ({}, {} {})",
        evaluation.limit,
        match evaluation.strength {
            Strength::Strong => "strong",
            Strength::Soft => "soft",
        },
        evaluation.bound.words(),
        evaluation.value
    );
    match evaluation.violations.as_slice() {
        [only] if evaluation.subjects == "project" => format!("{head}: project at {}", only.value),
        [worst, ..] => format!(
            "{head}: {} beyond it: {}; worst {} at {}",
            evaluation.subjects,
            evaluation.violations.len(),
            worst.subject,
            worst.value
        ),
        [] => format!("{head}: exceeded"),
    }
}

/// Judges every limit against current evidence and compares the project's
/// limits with the standard and with the config's previous commit.
pub(crate) fn evaluate(config: &LensConfig, evidence: &Evidence) -> Report {
    let measurements = Measurements::load(evidence);
    let evaluations = STANDARD
        .iter()
        .map(|limit| {
            judge(
                limit,
                &config.limits,
                measurements.observe(limit.metric, &config.project_root),
            )
        })
        .collect();
    let previous_commit = previous::compare(config.config_file.as_deref());
    Report {
        evaluations,
        softened: softenings(&config.limits, previous_commit.limits.as_ref()),
        previous_commit,
    }
}

/// Every limit set looser than the standard, or than in `previous`.
fn softenings(config: &Config, previous: Option<&Config>) -> Vec<Softening> {
    STANDARD
        .iter()
        .filter_map(|limit| {
            let value = config.effective(limit);
            let previous = previous.map(|previous| previous.effective(limit));
            let mut softer_than = Vec::new();
            if softer(limit, value, limit.standard) {
                softer_than.push("standard");
            }
            if previous.is_some_and(|previous| softer(limit, value, previous)) {
                softer_than.push("previous-commit");
            }
            (!softer_than.is_empty()).then_some(Softening {
                limit: limit.id,
                value,
                standard: limit.standard,
                previous,
                softer_than,
            })
        })
        .collect()
}

/// What the evidence says about one limit.
#[derive(Debug)]
enum Observed {
    /// One value per function, file or module.
    Each(Vec<(String, f64)>),
    /// One value for the project; `None` when nothing was measured.
    Project(Option<f64>),
}

/// Observations, a note when they come from partial evidence, or why there
/// are none.
type Observation = std::result::Result<(Observed, Option<String>), String>;

fn judge(limit: &'static Limit, config: &Config, observation: Observation) -> Evaluation {
    let value = config.effective(limit);
    let mut evaluation = Evaluation {
        limit: limit.id,
        strength: limit.strength,
        bound: limit.bound,
        standard: limit.standard,
        configured: config.0.get(limit.id).copied(),
        value,
        status: Status::Passed,
        observed: None,
        violations: Vec::new(),
        reason: None,
        subjects: limit.metric.subjects(),
    };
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
        Observed::Project(Some(observed)) => vec![("project".to_string(), observed)],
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
    evaluation.violations = values
        .into_iter()
        .filter(|(_, observed)| limit.bound.breached(*observed, value))
        .map(|(subject, observed)| Violation {
            subject,
            value: round2(observed),
        })
        .collect();
    if !evaluation.violations.is_empty() {
        evaluation.status = Status::Exceeded;
    }
    evaluation
}

/// One tool's rows and a note if its evidence is partial, or why the rows
/// cannot be judged.
type Loaded<T> = std::result::Result<(Vec<T>, Option<String>), String>;

fn load<T: Table>(evidence: &Evidence, tool: &str) -> Loaded<T> {
    let state = evidence.state(tool);
    if matches!(state.status, InputStatus::Missing | InputStatus::Stale) {
        return Err(state
            .reason
            .unwrap_or_else(|| format!("{tool} evidence is not current")));
    }
    let rows = evidence
        .rows::<T>(tool)
        .map_err(|error| format!("reading {tool} evidence: {error:#}"))?;
    let note = (state.status == InputStatus::Partial).then(|| {
        let detail = state.reason.map(|reason| format!(": {reason}"));
        format!("{tool} evidence is partial{}", detail.unwrap_or_default())
    });
    Ok((rows, note))
}

/// The evidence limits judge, read once.
struct Measurements {
    functions: Loaded<FunctionHotspot>,
    halstead: Loaded<Halstead>,
    files: Loaded<ModuleHotspot>,
    duplication: Loaded<CloneSummary>,
    clone_groups: Loaded<CloneGroup>,
    locality: Loaded<Locality>,
}

impl Measurements {
    fn load(evidence: &Evidence) -> Self {
        Self {
            functions: load(evidence, "hotspots"),
            halstead: load(evidence, "hotspots"),
            files: load(evidence, "hotspots"),
            duplication: load(evidence, "clones"),
            clone_groups: load(evidence, "clones"),
            locality: load(evidence, "locality"),
        }
    }

    fn observe(&self, metric: Metric, root: &Path) -> Observation {
        let relative = |path: &str| project_relative_path(root, path);
        let function = |row: &FunctionHotspot| {
            format!(
                "{}:{} {}",
                relative(&row.path),
                row.start_line,
                row.qualified_name
            )
        };
        match metric {
            Metric::FunctionScore => each(&self.functions, |row| {
                row.score.map(|score| (function(row), score))
            }),
            Metric::FunctionCyclomatic => each(&self.functions, |row| {
                Some((function(row), row.cyclomatic_complexity as f64))
            }),
            Metric::FunctionCognitive => each(&self.functions, |row| {
                Some((function(row), row.cognitive_complexity as f64))
            }),
            Metric::FunctionEffort => each(&self.halstead, |row| {
                let effort = row.effort.filter(|_| row.kind == "function")?;
                Some((format!("{} {}", relative(&row.path), row.subject), effort))
            }),
            Metric::FileLines => each(&self.files, |row| {
                Some((relative(&row.path), row.sloc as f64))
            }),
            Metric::ModuleLocality => each(&self.locality, |row| {
                Some((relative(&row.path), row.locality_score))
            }),
            Metric::Duplication => project(&self.duplication, |rows| {
                rows.first().map(|summary| summary.duplication_percent)
            }),
            Metric::AstCloneGroups => project(&self.clone_groups, |rows| {
                Some(rows.iter().filter(|group| group.engine == "ast").count() as f64)
            }),
            Metric::MeanModuleLocality => project(&self.locality, |rows| {
                (!rows.is_empty()).then(|| {
                    rows.iter().map(|row| row.locality_score).sum::<f64>() / rows.len() as f64
                })
            }),
        }
    }
}

fn each<T>(loaded: &Loaded<T>, value: impl Fn(&T) -> Option<(String, f64)>) -> Observation {
    let (rows, note) = loaded.as_ref().map_err(Clone::clone)?;
    Ok((
        Observed::Each(rows.iter().filter_map(value).collect()),
        note.clone(),
    ))
}

fn project<T>(loaded: &Loaded<T>, value: impl Fn(&[T]) -> Option<f64>) -> Observation {
    let (rows, note) = loaded.as_ref().map_err(Clone::clone)?;
    Ok((Observed::Project(value(rows)), note.clone()))
}
