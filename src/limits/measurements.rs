//! The evidence limits judge, read once, and what it says about one limit
//! for one class of code.
use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;

use super::{Metric, Relief};
use crate::evidence::Evidence;
use crate::evidence::InputStatus;
use crate::facts::CodeClass;
use crate::schema::{
    CloneClassSummary, CloneGroup, FunctionHotspot, Halstead, Locality, ModuleHotspot,
};
use crate::store::Table;
use crate::util::{project_relative_path, round2};

/// What the evidence says about one limit.
#[derive(Debug)]
pub(super) enum Observed {
    /// One value per function, file or module.
    Each(Vec<(String, f64)>),
    /// One value for the class; `None` when nothing was measured.
    Project(Option<f64>),
}

/// Observations, a note when they come from partial evidence, or why there
/// are none.
pub(super) type Observation = std::result::Result<(Observed, Option<String>), String>;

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

/// One measured module, as `[[limits.shared_modules]]` reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Module {
    #[serde(skip)]
    pub(super) id: String,
    pub(super) class: CodeClass,
    /// Its measured locality score.
    pub(super) score: f64,
    /// Modules that depend on it.
    pub(super) users: usize,
    /// Its dependencies of its own, and how many of them cost nothing.
    pub(super) dependencies: usize,
    pub(super) allowance: usize,
    /// 100 minus its score: the points an acceptance excuses.
    #[serde(skip)]
    pub(super) shortfall: f64,
}

/// The evidence limits judge, read once.
pub(super) struct Measurements {
    functions: Loaded<FunctionHotspot>,
    halstead: Loaded<Halstead>,
    files: Loaded<ModuleHotspot>,
    duplication: Loaded<CloneClassSummary>,
    clone_groups: Loaded<CloneGroup>,
    locality: Loaded<Locality>,
    /// Modules accepted as shared: they count as 100 in their class's mean
    /// locality and are not reported below the per-module limit.
    accepted: BTreeSet<String>,
}

impl Measurements {
    pub(super) fn load(evidence: &Evidence) -> Self {
        Self {
            functions: load(evidence, "hotspots"),
            halstead: load(evidence, "hotspots"),
            files: load(evidence, "hotspots"),
            duplication: load(evidence, "clones"),
            clone_groups: load(evidence, "clones"),
            locality: load(evidence, "locality"),
            accepted: BTreeSet::new(),
        }
    }

    /// The measured modules, as shared modules are judged; none without
    /// locality evidence to judge.
    pub(super) fn modules(&self) -> Vec<Module> {
        let Ok((rows, _)) = &self.locality else {
            return Vec::new();
        };
        let modules = rows.iter().map(|row| Module {
            id: row.identity.module_id.clone(),
            class: CodeClass::parse(&row.code_class).unwrap_or_default(),
            score: row.locality_score,
            users: row.inbound_dependencies,
            dependencies: row.outbound_dependencies,
            allowance: Locality::outbound_allowance(row.identity.is_entrypoint),
            shortfall: round2(100.0 - row.locality_score),
        });
        modules.collect()
    }

    /// Counts the modules with these ids as 100 in their class's mean and
    /// leaves them out of the per-module limit.
    pub(super) fn accept(&mut self, modules: BTreeSet<String>) {
        self.accepted = modules;
    }

    /// The measured and the judged mean locality of `class`, when accepted
    /// shared modules raised it.
    pub(super) fn relief(&self, class: CodeClass) -> Option<Relief> {
        let (rows, _) = self.locality.as_ref().ok()?;
        let ours = rows.iter().filter(|row| row.code_class == class.as_str());
        let ours = ours.collect::<Vec<_>>();
        let accepted = ours
            .iter()
            .filter(|row| self.accepted.contains(&row.identity.module_id));
        let excused = accepted
            .map(|row| 100.0 - row.locality_score)
            .collect::<Vec<_>>();
        let count = ours.len() as f64;
        let measured = ours.iter().map(|row| row.locality_score).sum::<f64>();
        let judged = ours.iter().map(|row| self.judged_score(row)).sum::<f64>();
        (!excused.is_empty()).then(|| Relief {
            measured: round2(measured / count),
            judged: round2(judged / count),
            accepted: excused.len(),
            excused: round2(excused.iter().sum()),
        })
    }

    /// A module's score as its class's mean counts it.
    fn judged_score(&self, row: &Locality) -> f64 {
        if self.accepted.contains(&row.identity.module_id) {
            100.0
        } else {
            row.locality_score
        }
    }

    /// What the evidence of `class` says about `metric`.
    pub(super) fn observe(&self, metric: Metric, class: CodeClass, root: &Path) -> Observation {
        let class = class.as_str();
        let relative = |path: &str| project_relative_path(root, path);
        match metric {
            Metric::FunctionScore => self.functions(class, root, |row| row.score),
            Metric::FunctionCyclomatic => {
                self.functions(class, root, |row| Some(row.cyclomatic_complexity as f64))
            }
            Metric::FunctionCognitive => {
                self.functions(class, root, |row| Some(row.cognitive_complexity as f64))
            }
            Metric::FunctionEffort => each(&self.halstead, |row| {
                let ours = row.kind == "function" && row.code_class == class;
                let effort = row.counts.effort.filter(|_| ours)?;
                Some((format!("{} {}", relative(&row.path), row.subject), effort))
            }),
            Metric::FileLines => each(&self.files, |row| {
                (row.code_class == class).then(|| (relative(&row.path), row.sloc as f64))
            }),
            Metric::ModuleLocality => each(&self.locality, |row| {
                // An accepted shared module's own line replaces its warning.
                let accepted = self.accepted.contains(&row.identity.module_id);
                (row.code_class == class && !accepted)
                    .then(|| (relative(&row.identity.path), row.locality_score))
            }),
            metric => self.whole(metric, class),
        }
    }

    /// Each function of `class` with its `value`.
    fn functions(
        &self,
        class: &str,
        root: &Path,
        value: fn(&FunctionHotspot) -> Option<f64>,
    ) -> Observation {
        each(&self.functions, |row| {
            let path = project_relative_path(root, &row.path);
            let subject = format!("{path}:{} {}", row.start_line, row.qualified_name);
            (row.code_class == class).then_some((subject, value(row)?))
        })
    }

    /// The value of a project-wide `metric` for `class`.
    fn whole(&self, metric: Metric, class: &str) -> Observation {
        match metric {
            Metric::Duplication => project(&self.duplication, |rows| {
                let summary = rows.iter().find(|summary| summary.code_class == class);
                summary.map(|summary| summary.duplication_percent)
            }),
            Metric::AstCloneGroups => project(&self.clone_groups, |rows| {
                let groups = rows.iter().filter(|group| group.engine == "ast");
                Some(groups.filter(|group| group.code_class == class).count() as f64)
            }),
            _ => project(&self.locality, |rows| {
                let ours = rows.iter().filter(|row| row.code_class == class);
                let scores = ours.map(|row| self.judged_score(row)).collect::<Vec<_>>();
                (!scores.is_empty()).then(|| scores.iter().sum::<f64>() / scores.len() as f64)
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
