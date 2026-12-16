use anyhow::Result;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::measurement::Rows;
use crate::schema::{MapNode, RepositoryOutcome, ValidationProject};
use crate::store::Store;
use crate::util::round2;

/// Retrospective ranking association between each project's stored map
/// scores and its stored repository outcomes. Association is not causation
/// or a defect probability; pooled averages are a SQL query away.
pub(crate) fn run(
    projects: &[String],
    output_dir: PathBuf,
    include_inferred: bool,
) -> Result<PathBuf> {
    let mut rows = Vec::new();
    for specification in projects {
        let (name, path) = specification.split_once('=').ok_or_else(|| {
            anyhow::anyhow!("project must use name=/path syntax: {specification}")
        })?;
        rows.push(validate_project(name, Path::new(path), include_inferred)?);
    }
    let mut table = Rows::default();
    table.add(rows);
    table.replace(&output_dir, "validation")
}

fn validate_project(name: &str, path: &Path, include_inferred: bool) -> Result<ValidationProject> {
    let analysis = if path.join(crate::store::FILE_NAME).is_file() {
        path.to_path_buf()
    } else {
        path.join("target/analysis")
    };
    let mut row = ValidationProject {
        name: name.into(),
        path: crate::util::normalize_slashes(&analysis),
        status: "missing-input".into(),
        include_inferred,
        ranked_module_count: 0,
        labeled_outcome_module_count: 0,
        precision_at_10: None,
        recall_at_10: None,
        mean_percentile_rank: None,
        top_quartile_lift: None,
        scorable_outcome_modules: 0,
        top_10_hits: 0,
    };
    if !analysis.join(crate::store::FILE_NAME).is_file() {
        return Ok(row);
    }
    let store = Store::open(&analysis)?;
    let ranked = ranked_modules(store.rows::<MapNode>("map")?);
    let labels = outcome_modules(
        &store.rows::<RepositoryOutcome>("repository-outcomes")?,
        include_inferred,
    );
    row.status = if labels.is_empty() {
        "no-labels"
    } else if ranked.is_empty() {
        "no-scores"
    } else {
        "validated"
    }
    .into();
    row.ranked_module_count = ranked.len() as u64;
    row.labeled_outcome_module_count = labels.len() as u64;
    ranking_metrics(&ranked, &labels, &mut row);
    Ok(row)
}

fn ranked_modules(nodes: Vec<MapNode>) -> Vec<(String, String, f64)> {
    let mut modules = nodes
        .into_iter()
        .filter_map(|node| Some((node.id, node.module_key, node.total_score?)))
        .collect::<Vec<_>>();
    modules.sort_by(|left, right| right.2.total_cmp(&left.2));
    modules
}

fn outcome_modules(outcomes: &[RepositoryOutcome], include_inferred: bool) -> BTreeSet<String> {
    outcomes
        .iter()
        .filter(|outcome| include_inferred || outcome.evidence_class == "reviewed-label")
        .flat_map(|outcome| outcome.modules.lines().map(str::to_string))
        .filter(|module| !module.is_empty())
        .collect()
}

fn ranking_metrics(
    ranked: &[(String, String, f64)],
    labels: &BTreeSet<String>,
    row: &mut ValidationProject,
) {
    if ranked.is_empty() || labels.is_empty() {
        return;
    }
    let matches = ranked
        .iter()
        .enumerate()
        .filter(|(_, (id, module, _))| label_matches(labels, id, module))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let cutoff = ranked.len().min(10);
    let top_hits = ranked_before(&matches, cutoff);
    row.precision_at_10 = Some(round2(top_hits as f64 / cutoff as f64));
    row.recall_at_10 = Some(if matches.is_empty() {
        0.0
    } else {
        round2(top_hits as f64 / matches.len() as f64)
    });
    row.mean_percentile_rank = mean_percentile_rank(&matches, ranked.len());
    row.top_quartile_lift = top_quartile_lift(&matches, ranked.len());
    row.scorable_outcome_modules = matches.len() as u64;
    row.top_10_hits = top_hits as u64;
}

/// How many of the labelled modules' ranks fall before `cutoff`.
fn ranked_before(matches: &[usize], cutoff: usize) -> usize {
    matches.iter().filter(|index| **index < cutoff).count()
}

/// The mean percentile of the labelled modules' ranks among `count` ranked
/// modules, 100 for the top.
fn mean_percentile_rank(matches: &[usize], count: usize) -> Option<f64> {
    let percentile = |index: usize| {
        if count == 1 {
            100.0
        } else {
            (1.0 - index as f64 / (count - 1) as f64) * 100.0
        }
    };
    let sum = matches.iter().map(|index| percentile(*index)).sum::<f64>();
    (!matches.is_empty()).then(|| round2(sum / matches.len() as f64))
}

/// How much more often labelled modules rank in the top quartile of `count`
/// than overall.
fn top_quartile_lift(matches: &[usize], count: usize) -> Option<f64> {
    let quartile = count.div_ceil(4).max(1);
    let overall_rate = matches.len() as f64 / count as f64;
    let top_rate = ranked_before(matches, quartile) as f64 / quartile as f64;
    (overall_rate != 0.0).then(|| round2(top_rate / overall_rate))
}

fn label_matches(labels: &BTreeSet<String>, id: &str, module: &str) -> bool {
    labels.contains(id)
        || labels.contains(module)
        || labels
            .iter()
            .any(|label| id.ends_with(&format!("::{label}")))
}

#[cfg(test)]
mod tests {
    use super::ranking_metrics;
    use std::collections::BTreeSet;

    #[test]
    fn ranking_validation_rewards_outcomes_near_the_top() -> anyhow::Result<()> {
        let ranked = (0..20)
            .map(|index| {
                (
                    format!("pkg::target::m{index}"),
                    format!("m{index}"),
                    (20 - index) as f64,
                )
            })
            .collect::<Vec<_>>();
        let labels = BTreeSet::from(["m0".to_string(), "m1".to_string()]);
        let mut row = super::validate_project("p", std::path::Path::new("/nonexistent"), false)?;
        assert_eq!(row.status, "missing-input");
        ranking_metrics(&ranked, &labels, &mut row);
        assert_eq!(row.recall_at_10, Some(1.0));
        assert!(row.top_quartile_lift.is_some_and(|lift| lift > 1.0));
        Ok(())
    }
}
