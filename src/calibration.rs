use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::Rows;
use crate::schema::{
    CalibrationDistribution, CalibrationHotspot, CalibrationProject, CalibrationThreshold,
    CohesionSummary, FunctionHotspot, MapNode, ModuleHotspot,
};
use crate::tool::MeasureTool;
use crate::util::{bundled_helper_manifest, round2};

const CALIBRATION_TOOLS: [MeasureTool; 6] = [
    MeasureTool::Hotspots,
    MeasureTool::Correctness,
    MeasureTool::Locality,
    MeasureTool::Leverage,
    MeasureTool::ModuleCohesion,
    MeasureTool::Map,
];

pub(crate) fn run(project_specs: &[String], output_dir: PathBuf) -> Result<PathBuf> {
    if project_specs.is_empty() {
        bail!("calibration requires at least one --project NAME=PATH");
    }
    let projects = calibration_projects(project_specs)?;
    fs::create_dir_all(&output_dir)?;
    let helper_manifest = bundled_helper_manifest()?;
    let mut pool = CalibrationPool::default();
    for (name, root) in projects {
        pool.add(calibrate_project(
            name,
            root,
            &output_dir,
            &helper_manifest,
        )?);
    }
    let rows = pool.rows();
    let store = crate::store::Store::open(&output_dir)?;
    store.transaction(|transaction| {
        transaction.clear("calibration")?;
        rows.insert(transaction, "calibration")
    })?;
    Ok(store.path().to_path_buf())
}

struct ProjectCalibration {
    project: CalibrationProject,
    distributions: Vec<CalibrationDistribution>,
    hotspots: Vec<CalibrationHotspot>,
    function_scores: Vec<f64>,
    module_scores: Vec<f64>,
    total_scores: Vec<f64>,
    cyclomatic_complexities: Vec<f64>,
    cognitive_complexities: Vec<f64>,
}

#[derive(Default)]
struct CalibrationPool {
    projects: Vec<CalibrationProject>,
    distributions: Vec<CalibrationDistribution>,
    hotspots: Vec<CalibrationHotspot>,
    function_scores: Vec<f64>,
    module_scores: Vec<f64>,
    total_scores: Vec<f64>,
    cyclomatic_complexities: Vec<f64>,
    cognitive_complexities: Vec<f64>,
}

impl CalibrationPool {
    fn add(&mut self, project: ProjectCalibration) {
        self.function_scores.extend(project.function_scores);
        self.module_scores.extend(project.module_scores);
        self.total_scores.extend(project.total_scores);
        self.cyclomatic_complexities
            .extend(project.cyclomatic_complexities);
        self.cognitive_complexities
            .extend(project.cognitive_complexities);
        self.projects.push(project.project);
        self.distributions.extend(project.distributions);
        self.hotspots.extend(project.hotspots);
    }

    /// Per-project rows plus pooled distributions (`project` empty) and
    /// exploratory thresholds. Pooled identity totals are a SQL sum away.
    fn rows(self) -> Rows {
        let mut distributions = self.distributions;
        let mut thresholds = Vec::new();
        for (metric, values) in [
            ("function_hotspot_score", &self.function_scores),
            ("module_hotspot_score", &self.module_scores),
            ("total_score", &self.total_scores),
            ("cyclomatic_complexity", &self.cyclomatic_complexities),
            ("cognitive_complexity", &self.cognitive_complexities),
        ] {
            distributions.push(distribution("", metric, values));
            if !metric.ends_with("complexity") {
                thresholds.push(threshold(metric, values));
            }
        }
        let mut rows = Rows::default();
        rows.add(self.projects)
            .add(distributions)
            .add(thresholds)
            .add(self.hotspots);
        rows
    }
}

fn calibrate_project(
    name: String,
    root: PathBuf,
    output_dir: &Path,
    helper_manifest: &Path,
) -> Result<ProjectCalibration> {
    let config = calibration_config(&name, root.clone(), output_dir, helper_manifest)?;
    let context = RunContext::new(&config, &CALIBRATION_TOOLS)
        .with_context(|| format!("extracting calibration facts for {name}"))?;
    let evidence = calibration_evidence(&config, &context)?;
    let function_scores = scores_where(&evidence, "function", "score");
    let module_scores = scores_where(&evidence, "module", "score");
    let total_scores = map_scores(&evidence, "total_score");
    let cyclomatic_complexities = scores_where(&evidence, "function", "cyclomatic_complexity");
    let cognitive_complexities = scores_where(&evidence, "function", "cognitive_complexity");
    let project = project_row(&name, &root, &config, &context, &evidence);
    let mut distributions = vec![
        distribution(&name, "function_hotspot_score", &function_scores),
        distribution(&name, "module_hotspot_score", &module_scores),
    ];
    for metric in [
        "maintainability_risk",
        "change_risk",
        "correctness_risk",
        "architectural_risk",
        "quality_risk",
    ] {
        distributions.push(distribution(&name, metric, &map_scores(&evidence, metric)));
    }
    distributions.push(distribution(&name, "total_score", &total_scores));
    let mut top = top_hotspots(&name, &evidence, "function", 10);
    top.extend(top_hotspots(&name, &evidence, "module", 10));
    Ok(ProjectCalibration {
        project,
        distributions,
        hotspots: top,
        function_scores,
        module_scores,
        total_scores,
        cyclomatic_complexities,
        cognitive_complexities,
    })
}

fn calibration_config(
    name: &str,
    root: PathBuf,
    output_dir: &Path,
    helper_manifest: &Path,
) -> Result<LensConfig> {
    let source_roots = calibration_source_roots(&root);
    if source_roots.is_empty() {
        bail!("calibration project {name} has no discoverable Rust source roots");
    }
    LensConfig::for_sources(
        name,
        root,
        source_roots,
        output_dir.join(safe_name(name)),
        helper_manifest,
    )
}

fn calibration_evidence(config: &LensConfig, context: &RunContext) -> Result<Value> {
    let store = crate::store::Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        crate::commands::project::measure::measure_into(
            transaction,
            config,
            context,
            &CALIBRATION_TOOLS,
        )?;
        context
            .snapshot
            .ensure_unchanged(config, "before publishing")?;
        let mut rows = Rows::default();
        rows.add(transaction.rows::<FunctionHotspot>("hotspots")?)
            .add(transaction.rows::<ModuleHotspot>("hotspots")?)
            .add(transaction.rows::<MapNode>("map")?)
            .add(transaction.rows::<CohesionSummary>("module-cohesion")?);
        Ok(rows.json())
    })
}

fn project_row(
    name: &str,
    root: &Path,
    config: &LensConfig,
    context: &RunContext,
    evidence: &Value,
) -> CalibrationProject {
    let identity_backends =
        context
            .source_facts
            .iter()
            .fold(BTreeMap::<String, usize>::new(), |mut counts, fact| {
                *counts.entry(fact.identity_backend.clone()).or_default() += 1;
                counts
            });
    let function_count = context
        .source_facts
        .iter()
        .map(|fact| fact.items.functions.len())
        .sum::<usize>();
    let sloc = context
        .source_facts
        .iter()
        .map(|fact| fact.source.source_nonblank_line_count)
        .sum::<usize>();
    let module_count = evidence["map_node"].as_array().map_or(0, Vec::len);
    let unknown_modules = evidence["map_node"].as_array().map_or(0, |nodes| {
        nodes
            .iter()
            .filter(|node| node["unknown_metrics"] != "")
            .count()
    });
    let identity = &context.identity_resolution;
    CalibrationProject {
        name: name.into(),
        path: crate::util::normalize_slashes(root),
        git_revision: git_revision(&config.project_root),
        rust_file_count: context.source_facts.len() as u64,
        function_count: function_count as u64,
        module_count: module_count as u64,
        source_nonblank_lines: sloc as u64,
        cargo_identity_percent: percent(
            *identity_backends.get("cargo_metadata").unwrap_or(&0),
            context.source_facts.len(),
        ),
        unknown_module_count: unknown_modules as u64,
        unknown_module_percent: percent(unknown_modules, module_count),
        change_entropy: evidence["cohesion_summary"][0]["change_entropy"].as_f64(),
        identity_backend: identity.backend.clone(),
        identity_complete: identity.complete,
        reference_count: identity.reference_count as u64,
        resolved_count: identity.resolved_count as u64,
        local_definition_count: identity.local_definition_count as u64,
        unresolved_count: identity.unresolved_count as u64,
    }
}

fn parse_project(spec: &str) -> Result<(String, PathBuf)> {
    let (name, path) = spec
        .split_once('=')
        .with_context(|| format!("invalid --project {spec:?}; expected NAME=PATH"))?;
    if name.trim().is_empty() || path.trim().is_empty() {
        bail!("invalid --project {spec:?}; expected NAME=PATH");
    }
    let path = path.trim();
    let root =
        fs::canonicalize(path).with_context(|| format!("resolving calibration project {path}"))?;
    Ok((name.trim().to_string(), root))
}

fn calibration_projects(specs: &[String]) -> Result<Vec<(String, PathBuf)>> {
    let projects = specs
        .iter()
        .map(|spec| parse_project(spec))
        .collect::<Result<Vec<_>>>()?;
    let mut outputs = std::collections::BTreeSet::new();
    for (name, _) in &projects {
        anyhow::ensure!(
            outputs.insert(safe_name(name)),
            "calibration project names collide after path normalization: {name}"
        );
    }
    Ok(projects)
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn calibration_source_roots(root: &Path) -> Vec<PathBuf> {
    let conventional = root.join("src");
    if conventional.is_dir() {
        return vec![conventional];
    }
    let crates = root.join("crates");
    let Ok(entries) = fs::read_dir(crates) else {
        return Vec::new();
    };
    let mut roots = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let src = entry.path().join("src");
            if src.is_dir() {
                Some(src)
            } else if entry.path().join("main.rs").is_file() {
                Some(entry.path())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    roots.sort();
    roots
}

/// Hotspot rows of one kind (`function` or `module`) from the typed view.
fn hotspot_rows<'a>(hotspots: &'a Value, kind: &str) -> impl Iterator<Item = &'a Value> {
    hotspots[format!("{kind}_hotspot")]
        .as_array()
        .into_iter()
        .flatten()
}

fn scores_where(rows: &Value, kind: &str, field: &str) -> Vec<f64> {
    hotspot_rows(rows, kind)
        .filter_map(|row| row[field].as_f64())
        .collect()
}

fn map_scores(map: &Value, field: &str) -> Vec<f64> {
    map["map_node"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node[field].as_f64())
        .collect()
}

fn top_hotspots(project: &str, rows: &Value, kind: &str, limit: usize) -> Vec<CalibrationHotspot> {
    let mut rows = hotspot_rows(rows, kind)
        .filter_map(|row| Some((row["score"].as_f64()?, row)))
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| right.0.total_cmp(&left.0));
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    rows.into_iter()
        .take(limit)
        .enumerate()
        .map(|(rank, (score, row))| CalibrationHotspot {
            project: project.into(),
            kind: kind.into(),
            rank: rank as u64 + 1,
            name: text(if kind == "function" {
                &row["qualified_name"]
            } else {
                &row["path"]
            }),
            module_key: text(&row["module_key"]),
            path: text(&row["path"]),
            start_line: row["start_line"].as_u64().unwrap_or(1),
            score,
        })
        .collect()
}

fn distribution(project: &str, metric: &str, values: &[f64]) -> CalibrationDistribution {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mean = if sorted.is_empty() {
        0.0
    } else {
        sorted.iter().sum::<f64>() / sorted.len() as f64
    };
    CalibrationDistribution {
        project: project.into(),
        metric: metric.into(),
        count: sorted.len() as u64,
        mean: round2(mean),
        p50: percentile(&sorted, 0.50),
        p75: percentile(&sorted, 0.75),
        p90: percentile(&sorted, 0.90),
        p95: percentile(&sorted, 0.95),
        p99: percentile(&sorted, 0.99),
        max: sorted.last().copied().map(round2).unwrap_or_default(),
    }
}

fn threshold(metric: &str, values: &[f64]) -> CalibrationThreshold {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    CalibrationThreshold {
        metric: metric.into(),
        watch_at_p90: percentile(&sorted, 0.90),
        high_at_p95: percentile(&sorted, 0.95),
        extreme_at_p99: percentile(&sorted, 0.99),
    }
}

fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    round2(crate::measurement::percentile(sorted, quantile))
}

fn percent(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        0.0
    } else {
        round2(part as f64 * 100.0 / whole as f64)
    }
}

fn git_revision(root: &Path) -> Option<String> {
    crate::command_runner::checked_output(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root),
        std::time::Duration::from_secs(3),
    )
    .ok()
    .map(|output| output.stdout)
    .map(|revision| revision.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::{distribution, threshold};

    #[test]
    fn calibration_statistics_use_empirical_percentiles() {
        let values = [1.0, 2.0, 3.0, 10.0];
        assert_eq!(crate::measurement::percentile(&[], 0.95), 0.0);
        assert_eq!(crate::measurement::percentile(&[1.234], 0.5), 1.234);
        assert_eq!(distribution("", "m", &[1.234]).p95, 1.23);
        let pooled = distribution("", "m", &values);
        assert_eq!(
            (
                pooled.count,
                pooled.mean,
                pooled.p50,
                pooled.p75,
                pooled.p99,
                pooled.max
            ),
            (4, 4.0, 3.0, 10.0, 10.0, 10.0)
        );
        let bands = threshold("m", &values);
        assert_eq!(
            (bands.watch_at_p90, bands.high_at_p95, bands.extreme_at_p99),
            (10.0, 10.0, 10.0)
        );
    }
}
