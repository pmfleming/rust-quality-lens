//! What a publication tells run history: read from the evidence transaction
//! right after a tool's rows are inserted, then handed to the recorder,
//! which keeps it only once the transaction commits.
use anyhow::Result;
use std::path::PathBuf;
use turso::Value;

use super::lifecycle::Seen;
use crate::config::LensConfig;
use crate::measurement::InputSnapshot;
use crate::schema::{
    AdoptionCapability, Artifact, ArtifactGap, CoverageMetric, Finding, ModuleHotspot,
    RepositoryOutcome,
};
use crate::store::Transaction;

/// One tool's publication, awaiting its transaction's outcome.
pub(super) struct Staged {
    pub(super) transaction: u64,
    pub(super) tool: String,
    pub(super) project: ProjectRef,
    pub(super) store: String,
    pub(super) complete: Option<bool>,
    pub(super) input_digest: Option<String>,
    pub(super) config_digest: Option<String>,
    pub(super) rustc_version: Option<String>,
    pub(super) row_count: i64,
    pub(super) rows_digest: String,
    pub(super) gaps: Vec<(String, String)>,
    pub(super) metrics: Vec<(String, f64)>,
    pub(super) modules: Vec<ModuleHotspot>,
    pub(super) coverage: Vec<(String, f64)>,
    pub(super) findings: Vec<Seen>,
    pub(super) capabilities: Vec<AdoptionCapability>,
    pub(super) outcomes: Vec<RepositoryOutcome>,
    pub(super) duration_ms: Option<i64>,
}

/// The project a publication measured.
#[derive(Clone)]
pub(super) struct ProjectRef {
    pub(super) root: PathBuf,
    pub(super) name: String,
    pub(super) record: bool,
}

impl ProjectRef {
    pub(super) fn of(config: &LensConfig) -> Self {
        Self {
            root: config.project_root.clone(),
            name: config.project_name.clone(),
            record: config.runs.record,
        }
    }
}

/// Tools whose evidence is static re-analysis: for unchanged inputs their
/// rows must not change (`contracts/determinism.md`).
pub(super) fn deterministic(tool: &str) -> bool {
    matches!(
        tool,
        "hotspots"
            | "clones"
            | "escape-hatches"
            | "reliability"
            | "type-health"
            | "architecture-rules"
            | "api-health"
            | "test-quality"
            | "locality"
            | "leverage"
            | "module-cohesion"
            | "map"
    )
}

/// Project-level metrics per tool. Each query takes the tool as `?1` and
/// returns either one row whose columns are metrics, or `(name, value)` rows
/// when the first column is named `metric`.
const METRICS: &[(&str, &str)] = &[
    (
        "*",
        "SELECT COUNT(*) AS findings FROM finding WHERE tool = ?1",
    ),
    (
        "*",
        "SELECT 'findings.' || severity AS metric, COUNT(*) FROM finding WHERE tool = ?1 GROUP BY severity",
    ),
    (
        "hotspots",
        "SELECT COUNT(*) AS modules, SUM(sloc) AS sloc, SUM(function_count) AS functions, \
         SUM(score) AS score_total, MAX(score) AS score_max, MAX(cyclomatic_max) AS cyclomatic_max, \
         MAX(cognitive_max) AS cognitive_max, \
         SUM(risk_level IN ('high', 'extreme')) AS high_risk_modules FROM module_hotspot WHERE tool = ?1",
    ),
    (
        "hotspots",
        "SELECT SUM(risk_level IN ('high', 'extreme')) AS high_risk_functions FROM function_hotspot WHERE tool = ?1",
    ),
    (
        "clones",
        "SELECT duplication_percent FROM clone_summary WHERE tool = ?1",
    ),
    (
        "clones",
        "SELECT COUNT(*) AS clone_groups FROM clone_group WHERE tool = ?1",
    ),
    (
        "escape-hatches",
        "SELECT SUM(total_count) AS escape_hatches, SUM(unsafe_count) AS unsafe FROM escape_hatch WHERE tool = ?1",
    ),
    (
        "type-health",
        "SELECT COUNT(*) AS types FROM type_health WHERE tool = ?1",
    ),
    (
        "coverage",
        "SELECT metric || '_coverage_percent' AS metric, percent FROM coverage_metric \
         WHERE tool = ?1 AND path IS NULL AND percent IS NOT NULL",
    ),
    (
        "function-risk",
        "SELECT COUNT(*) AS functions, MAX(crap) AS crap_max FROM function_risk WHERE tool = ?1",
    ),
    (
        "correctness-run",
        "SELECT test_count AS tests, failed AS tests_failed, unknown AS tests_unknown FROM test_run WHERE tool = ?1",
    ),
    (
        "correctness",
        "SELECT test_count AS tests, failed AS tests_failed, unknown AS tests_unknown FROM test_run WHERE tool = ?1",
    ),
    (
        "test-quality",
        "SELECT COUNT(*) AS tests FROM test_quality WHERE tool = ?1",
    ),
    (
        "practices",
        "SELECT check_count AS checks, passed AS checks_passed, failed_errors AS checks_failed_errors, \
         failed_warnings AS checks_failed_warnings, unavailable AS checks_unavailable, \
         skipped AS checks_skipped FROM practice_summary WHERE tool = ?1",
    ),
    (
        "practices",
        "SELECT rule_id || '.' || name AS metric, value FROM practice_metric WHERE tool = ?1",
    ),
    (
        "practices-slow",
        "SELECT rule_id || '.' || name AS metric, value FROM practice_metric WHERE tool = ?1",
    ),
    (
        "module-cohesion",
        "SELECT change_entropy FROM cohesion_summary WHERE tool = ?1",
    ),
    (
        "map",
        "SELECT COUNT(*) AS edges, SUM(layer_violation) AS layer_violations FROM map_edge WHERE tool = ?1",
    ),
    (
        "adoption",
        "SELECT 'capabilities.' || status AS metric, COUNT(*) FROM adoption_capability WHERE tool = ?1 GROUP BY status",
    ),
    (
        "performance",
        "SELECT COUNT(*) AS benchmarks FROM benchmark WHERE tool = ?1",
    ),
    (
        "semantic-api",
        "SELECT COUNT(*) AS api_items FROM api_item WHERE tool = ?1",
    ),
];

/// Reads what run history keeps about `tool`'s rows just inserted.
pub(super) fn capture(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    snapshot: &InputSnapshot,
    tool: &str,
) -> Result<Staged> {
    let artifact = transaction.rows::<Artifact>(tool)?.into_iter().next();
    let gaps = transaction
        .rows::<ArtifactGap>(tool)?
        .into_iter()
        .filter(|gap| gap.kind != "required")
        .map(|gap| (gap.kind, without_root(config, &gap.detail)))
        .collect();
    let (row_count, rows_digest) = transaction.digest(tool);
    let mut metrics = Vec::new();
    for (owner, sql) in METRICS {
        if *owner == "*" || *owner == tool {
            metrics.extend(metric_rows(transaction, sql, tool)?);
        }
    }
    let modules = if tool == "hotspots" {
        let mut modules = transaction.rows::<ModuleHotspot>(tool)?;
        for module in &mut modules {
            module.path = relative(config, &module.path);
        }
        modules
    } else {
        Vec::new()
    };
    let coverage = if tool == "coverage" {
        transaction
            .rows::<CoverageMetric>(tool)?
            .into_iter()
            .filter_map(|row| match (row.path, row.percent) {
                (Some(path), Some(percent)) if row.metric == "lines" => {
                    Some((relative(config, &path), percent))
                }
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };
    // Review publishes scoped `review:<tool>` copies; only whole-project
    // publications say anything about a finding's life.
    let findings = if tool.contains(':') {
        Vec::new()
    } else {
        transaction
            .rows::<Finding>(tool)?
            .into_iter()
            .map(|finding| Seen {
                path: finding
                    .path
                    .filter(|path| !path.is_empty())
                    .map(|path| relative(config, &path)),
                finding_id: finding.id,
                identity_version: finding.identity_version,
                rule_id: finding.rule_id,
                severity: finding.severity,
                line: finding.line,
                module_key: finding.module_key,
                message: finding.message,
            })
            .collect()
    };
    let capabilities = if tool == "adoption" {
        transaction.rows::<AdoptionCapability>(tool)?
    } else {
        Vec::new()
    };
    let outcomes = if tool == "repository-outcomes" {
        transaction.rows::<RepositoryOutcome>(tool)?
    } else {
        Vec::new()
    };
    let text = |key: &str| snapshot.fingerprint[key].as_str().map(str::to_string);
    Ok(Staged {
        findings,
        capabilities,
        outcomes,
        transaction: transaction.id(),
        tool: tool.to_string(),
        project: ProjectRef::of(config),
        store: crate::util::normalize_slashes(&config.output_dir),
        complete: artifact.as_ref().map(|artifact| artifact.complete),
        input_digest: artifact
            .as_ref()
            .map(|artifact| artifact.input_digest.clone()),
        config_digest: text("config_digest"),
        rustc_version: artifact.and_then(|artifact| artifact.rustc_version),
        row_count,
        rows_digest,
        gaps,
        metrics,
        modules,
        coverage,
        duration_ms: None,
    })
}

/// `text` with the project root removed from any paths it mentions, so the
/// same gap compares equal across clones of the project.
fn without_root(config: &LensConfig, text: &str) -> String {
    let root = crate::util::normalize_slashes(&config.project_root);
    text.replace(&format!("{root}/"), "")
}

/// `path` relative to the project root, so the same file compares equal
/// across clones of the project.
pub(super) fn relative(config: &LensConfig, path: &str) -> String {
    let path = std::path::Path::new(path);
    path.strip_prefix(&config.project_root).map_or_else(
        |_| crate::util::normalize_slashes(path),
        crate::util::normalize_slashes,
    )
}

fn metric_rows(transaction: &Transaction<'_>, sql: &str, tool: &str) -> Result<Vec<(String, f64)>> {
    let (names, rows) = transaction.query(sql, vec![Value::Text(tool.into())])?;
    let number = |value: &Value| match value {
        Value::Integer(number) => Some(*number as f64),
        Value::Real(number) => Some(*number),
        _ => None,
    };
    let mut metrics = Vec::new();
    for row in rows {
        if names.first().map(String::as_str) == Some("metric") {
            if let (Some(Value::Text(name)), Some(value)) =
                (row.first(), row.get(1).and_then(number))
            {
                metrics.push((name.clone(), value));
            }
        } else {
            for (name, value) in names.iter().zip(&row) {
                if let Some(value) = number(value) {
                    metrics.push((name.clone(), value));
                }
            }
        }
    }
    Ok(metrics)
}

#[cfg(test)]
mod tests {
    use super::{relative, without_root};

    #[test]
    fn paths_are_kept_relative_to_the_project() {
        let config = crate::config::LensConfig::test_config("p", std::path::Path::new("/work/p"));
        assert_eq!(relative(&config, "/work/p/src/lib.rs"), "src/lib.rs");
        assert_eq!(relative(&config, "src/lib.rs"), "src/lib.rs");
        assert_eq!(relative(&config, "/elsewhere/lib.rs"), "/elsewhere/lib.rs");
        assert_eq!(
            without_root(
                &config,
                "/work/p/src/a.rs:3: unexpanded macro; /work/p/src/b.rs"
            ),
            "src/a.rs:3: unexpanded macro; src/b.rs"
        );
    }
}
