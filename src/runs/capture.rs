//! What a publication tells run history: read from the evidence transaction
//! right after a tool's rows are inserted, then handed to the recorder,
//! which keeps it only once the transaction commits.
use anyhow::Result;
use std::path::PathBuf;
use turso::Value;

use super::lifecycle::Seen;
use super::schema::{Outcome, RunCapability, RunModule};
use crate::config::LensConfig;
use crate::measurement::InputSnapshot;
use crate::schema::{
    AdoptionCapability, Artifact, ArtifactGap, CoverageMetric, Finding, ModuleHotspot,
    RepositoryOutcome,
};
use crate::store::{Table, Transaction};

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
    pub(super) source_digest: Option<String>,
    pub(super) row_count: i64,
    pub(super) rows_digest: String,
    pub(super) gaps: Vec<(String, String)>,
    pub(super) metrics: Vec<(String, f64)>,
    /// Hotspot rows as run modules, not yet keyed to a run and project.
    pub(super) modules: Vec<RunModule>,
    pub(super) coverage: Vec<(String, f64)>,
    pub(super) findings: Vec<Seen>,
    /// Capability rows, not yet keyed to a run and project.
    pub(super) capabilities: Vec<RunCapability>,
    /// Outcome commits, not yet keyed, each with the paths it touched.
    pub(super) outcomes: Vec<(Outcome, String)>,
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
    let (row_count, rows_digest) = transaction.digest(tool);
    Ok(Staged {
        transaction: transaction.id(),
        tool: tool.to_string(),
        project: ProjectRef::of(config),
        store: crate::util::normalize_slashes(&config.output_dir),
        complete: artifact.as_ref().map(|artifact| artifact.complete),
        input_digest: artifact
            .as_ref()
            .map(|artifact| artifact.input_digest.clone()),
        config_digest: Some(settings_digest(config)),
        rustc_version: artifact.and_then(|artifact| artifact.rustc_version),
        source_digest: snapshot.fingerprint["source_digest"]
            .as_str()
            .map(str::to_string),
        row_count,
        rows_digest,
        gaps: gaps(transaction, config, tool)?,
        metrics: metrics(transaction, tool)?,
        modules: owned_rows::<ModuleHotspot>(transaction, tool, "hotspots")?
            .into_iter()
            .map(|module| run_module(config, module))
            .collect(),
        coverage: coverage(transaction, config, tool)?,
        findings: findings(transaction, config, tool)?,
        capabilities: owned_rows::<AdoptionCapability>(transaction, tool, "adoption")?
            .into_iter()
            .map(run_capability)
            .collect(),
        outcomes: owned_rows::<RepositoryOutcome>(transaction, tool, "repository-outcomes")?
            .into_iter()
            .map(run_outcome)
            .collect(),
        duration_ms: None,
    })
}

/// A hotspot row as the run module it records, with its path made relative.
fn run_module(config: &LensConfig, module: ModuleHotspot) -> RunModule {
    let count = |count: Option<usize>| count.and_then(|count| i64::try_from(count).ok());
    RunModule {
        path: relative(config, &module.path),
        module_key: Some(module.module_key),
        sloc: count(Some(module.sloc)),
        functions: count(module.function_count),
        cyclomatic_max: count(module.cyclomatic_max),
        cognitive_max: count(module.cognitive_max),
        score: module.score,
        risk_level: Some(module.risk_level),
        ..RunModule::default()
    }
}

fn run_capability(capability: AdoptionCapability) -> RunCapability {
    RunCapability {
        run_id: String::new(),
        project_id: String::new(),
        capability: capability.capability,
        tier: capability.tier,
        applicable: capability.applicable,
        status: capability.status,
        gate: capability.gate,
        changed_percent: capability.changed_percent,
        detail: capability.detail,
    }
}

/// An outcome commit and the paths it touched, one per line.
fn run_outcome(outcome: RepositoryOutcome) -> (Outcome, String) {
    let row = Outcome {
        project_id: String::new(),
        commit_hash: outcome.commit,
        kind: outcome.kind,
        timestamp: outcome.timestamp,
        subject: outcome.subject,
        evidence_class: outcome.evidence_class,
        first_run_id: String::new(),
    };
    (row, outcome.paths)
}

/// Digest of the project's settings that ignores where it is checked out
/// and where its evidence goes, so a clone or copy measured with otherwise
/// equal settings compares equal. Unlike the fingerprint's `config_digest`,
/// it keeps only the compilation configuration files inside the project;
/// a change to one outside it (such as `~/.cargo/config.toml`) is not seen.
fn settings_digest(config: &LensConfig) -> String {
    let mut settings = serde_json::to_value(config).unwrap_or_default();
    if let Some(settings) = settings.as_object_mut() {
        settings.remove("project_root");
    }
    let context = crate::lint_profiles::execution_context(&config.project_root);
    let root = crate::util::normalize_slashes(&config.project_root);
    let files = context["configuration_files"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(path, digest)| {
            let path = crate::util::normalize_slashes(std::path::Path::new(path));
            Some((
                path.strip_prefix(&format!("{root}/"))?.to_string(),
                digest.clone(),
            ))
        })
        .collect::<serde_json::Map<_, _>>();
    let text = serde_json::json!({
        "settings": settings,
        "environment": context["environment"],
        "registry_digest": context["registry_digest"],
        "project_files": files,
    })
    .to_string();
    crate::util::stable_hash(&without_root(config, &text))
}

/// `tool`'s rows of `T` when `tool` is `owner`, the only tool that fills it.
fn owned_rows<T: Table>(transaction: &Transaction<'_>, tool: &str, owner: &str) -> Result<Vec<T>> {
    if tool == owner {
        transaction.rows::<T>(tool)
    } else {
        Ok(Vec::new())
    }
}

/// Why the publication is partial, with project paths made relative.
fn gaps(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    tool: &str,
) -> Result<Vec<(String, String)>> {
    Ok(transaction
        .rows::<ArtifactGap>(tool)?
        .into_iter()
        .filter(|gap| gap.kind != "required")
        .map(|gap| (gap.kind, without_root(config, &gap.detail)))
        .collect())
}

/// Line coverage per file.
fn coverage(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    tool: &str,
) -> Result<Vec<(String, f64)>> {
    Ok(owned_rows::<CoverageMetric>(transaction, tool, "coverage")?
        .into_iter()
        .filter(|row| row.metric == "lines")
        .filter_map(|row| Some((relative(config, &row.path?), row.percent?)))
        .collect())
}

/// The findings a whole-project publication reported. Review publishes
/// scoped `review:<tool>` copies, which say nothing about a finding's life.
fn findings(transaction: &Transaction<'_>, config: &LensConfig, tool: &str) -> Result<Vec<Seen>> {
    if tool.contains(':') {
        return Ok(Vec::new());
    }
    Ok(transaction
        .rows::<Finding>(tool)?
        .into_iter()
        .filter(|finding| check_ran(finding.status.as_deref()))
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
            scope: finding.scope,
            policy_selected: finding.policy_selected,
        })
        .collect())
}

/// Whether a finding with this status says something about the code. A
/// practice check that could not run (its tool is missing, or it timed out)
/// fails policy as a finding, but run history keeps it only as the gap its
/// publication records; otherwise installing the tool would look like a fix.
fn check_ran(status: Option<&str>) -> bool {
    !matches!(status, Some("unavailable" | "timed-out"))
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

/// Project-level metrics of `tool`'s publication.
fn metrics(transaction: &Transaction<'_>, tool: &str) -> Result<Vec<(String, f64)>> {
    let mut metrics = Vec::new();
    for (_, sql) in METRICS
        .iter()
        .filter(|(owner, _)| *owner == "*" || *owner == tool)
    {
        let (names, rows) = transaction.query(sql, vec![Value::Text(tool.into())])?;
        let pairs = names.first().map(String::as_str) == Some("metric");
        for row in &rows {
            if pairs {
                metrics.extend(named_metric(row));
            } else {
                metrics.extend(
                    names
                        .iter()
                        .cloned()
                        .zip(row.iter().map(number))
                        .filter_map(|(name, value)| Some((name, value?))),
                );
            }
        }
    }
    Ok(metrics)
}

/// A `(metric, value)` row.
fn named_metric(row: &[Value]) -> Option<(String, f64)> {
    match row {
        [Value::Text(name), value, ..] => Some((name.clone(), number(value)?)),
        _ => None,
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(number) => Some(*number as f64),
        Value::Real(number) => Some(*number),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{check_ran, relative, settings_digest, without_root};
    use crate::config::LensConfig;
    use std::path::Path;

    #[test]
    fn checks_that_could_not_run_are_not_findings() {
        for status in [None, Some("failed"), Some("open")] {
            assert!(check_ran(status), "{status:?}");
        }
        for status in ["unavailable", "timed-out"] {
            assert!(!check_ran(Some(status)), "{status}");
        }
    }

    #[test]
    fn settings_compare_equal_across_checkouts_and_output_directories() {
        let first = LensConfig::test_config("p", Path::new("/work/p"));
        let mut copy = LensConfig::test_config("p", Path::new("/elsewhere/copy"));
        copy.output_dir = "/elsewhere/evidence".into();
        assert_eq!(settings_digest(&first), settings_digest(&copy));
        copy.identity_offline = !copy.identity_offline;
        assert_ne!(settings_digest(&first), settings_digest(&copy));
    }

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
