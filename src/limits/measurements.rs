//! The evidence limits judge, read once, and what it says about one limit
//! for one class of code.
use std::path::Path;

use super::Metric;
use crate::evidence::Evidence;
use crate::evidence::InputStatus;
use crate::facts::CodeClass;
use crate::schema::{
    CloneClassSummary, CloneGroup, FunctionHotspot, Halstead, Locality, ModuleHotspot,
};
use crate::store::Table;
use crate::util::project_relative_path;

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

/// The evidence limits judge, read once.
pub(super) struct Measurements {
    functions: Loaded<FunctionHotspot>,
    halstead: Loaded<Halstead>,
    files: Loaded<ModuleHotspot>,
    duplication: Loaded<CloneClassSummary>,
    clone_groups: Loaded<CloneGroup>,
    locality: Loaded<Locality>,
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
                (row.code_class == class)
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
                let scores = ours.map(|row| row.locality_score).collect::<Vec<_>>();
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
