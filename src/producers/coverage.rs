//! Line, region, function and branch coverage from cargo-llvm-cov.
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

use crate::command_runner::{CommandRequest, CommandStatus, run as run_command};
use crate::config::LensConfig;
use crate::contracts::{InputState, InputStatus};
use crate::facts::{FileFacts, RunContext};
use crate::measurement::{Produced, Rows, module_for_path};
use crate::schema::{CoverageLine, CoverageMetric};
use crate::store::Transaction;
use crate::util::{project_relative_path, round2};

const METRICS: [&str; 4] = ["lines", "regions", "functions", "branches"];

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Result<Produced> {
    // cargo-llvm-cov holds Cargo's build lock while tests execute. Starting it
    // recursively from a test would deadlock waiting for that same build.
    if std::env::var_os("CARGO_LLVM_COV").is_some() {
        return Ok(unavailable(
            "nested cargo-llvm-cov execution is unsupported",
            "unsupported_pattern",
        ));
    }
    if let Err(reason) = require_coverage_tool(config) {
        return Ok(unavailable(&reason, "missing_input"));
    }
    let temp = tempfile::tempdir()?;
    Ok(
        collect_coverage(config, context, &temp.path().join("coverage.json"))
            .unwrap_or_else(|reason| unavailable(&reason, "unsupported_pattern")),
    )
}

fn require_coverage_tool(config: &LensConfig) -> std::result::Result<(), String> {
    let arguments = ["llvm-cov", "--version"].map(str::to_string);
    let mut request = CommandRequest::new("cargo", &arguments, &config.project_root);
    request.timeout = Duration::from_secs(30);
    let outcome = run_command(request);
    if outcome.status == CommandStatus::Passed {
        Ok(())
    } else {
        Err(outcome
            .reason
            .unwrap_or_else(|| "cargo-llvm-cov is not installed".to_string()))
    }
}

fn collect_coverage(
    config: &LensConfig,
    context: &RunContext,
    output_path: &std::path::Path,
) -> std::result::Result<Produced, String> {
    execute_coverage(config, output_path)?;
    let data = read_coverage_data(output_path)?;
    let mut metrics = Vec::new();
    let mut lines = Vec::new();
    let mut file_count = 0;
    for file in data["files"]
        .as_array()
        .ok_or_else(|| "cargo llvm-cov output did not contain file coverage".to_string())?
    {
        if coverage_file(
            config,
            file,
            &context.source_facts,
            &mut metrics,
            &mut lines,
        )? {
            file_count += 1;
        }
    }
    if file_count == 0 && !context.source_facts.is_empty() {
        return Err("cargo llvm-cov reported no Rust files inside the configured project".into());
    }
    let totals = data
        .get("totals")
        .ok_or_else(|| "cargo llvm-cov output did not contain aggregate totals".to_string())?;
    for name in METRICS {
        metrics.push(metric(&totals[name], name, None)?);
    }
    let mut rows = Rows::default();
    rows.add(metrics).add(lines);
    Ok(Produced::rows_with_confidence(
        rows,
        json!({
            "complete": true,
            "partial": false,
            "confidence_scope": "dynamic_coverage",
            "required_inputs": ["cargo_llvm_cov", "successful_test_run"],
            "observed_inputs": {"cargo_llvm_cov": true, "covered_rust_files": file_count},
            "missing_input": [],
            "stale_input": [],
            "unsupported_pattern": [],
        }),
    ))
}

fn execute_coverage(
    config: &LensConfig,
    output_path: &std::path::Path,
) -> std::result::Result<(), String> {
    let mut arguments = vec![
        "llvm-cov".to_string(),
        "--json".to_string(),
        "--output-path".to_string(),
        output_path.to_string_lossy().to_string(),
    ];
    arguments.extend(config.verification.cargo_scope_arguments(true));
    config
        .verification
        .append_test_harness_arguments(&mut arguments);
    let mut request = CommandRequest::new("cargo", &arguments, &config.project_root);
    request.timeout = Duration::from_secs(config.verification.timeout_seconds);
    let outcome = run_command(request);
    if outcome.status == CommandStatus::Passed {
        Ok(())
    } else {
        Err(format!(
            "cargo llvm-cov failed: {} {}",
            outcome.stdout_tail, outcome.stderr_tail
        ))
    }
}

fn read_coverage_data(output_path: &std::path::Path) -> std::result::Result<Value, String> {
    let bytes = std::fs::read(output_path)
        .map_err(|error| format!("cargo llvm-cov did not write valid output: {error}"))?;
    let export: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("cargo llvm-cov output was not valid JSON: {error}"))?;
    export["data"]
        .as_array()
        .and_then(|data| data.first())
        .cloned()
        .ok_or_else(|| "cargo llvm-cov output did not contain a coverage data set".to_string())
}

/// Appends rows for one exported file; false when the file is outside the project.
fn coverage_file(
    config: &LensConfig,
    file: &Value,
    facts: &[FileFacts],
    metrics: &mut Vec<CoverageMetric>,
    lines: &mut Vec<CoverageLine>,
) -> std::result::Result<bool, String> {
    let filename = file["filename"]
        .as_str()
        .ok_or_else(|| "cargo llvm-cov emitted a file without a filename".to_string())?;
    if !filename.ends_with(".rs") {
        return Ok(false);
    }
    let absolute = if std::path::Path::new(filename).is_absolute() {
        std::path::PathBuf::from(filename)
    } else {
        config.project_root.join(filename)
    };
    if !absolute.starts_with(&config.project_root) {
        return Ok(false);
    }
    let path = project_relative_path(&config.project_root, filename);
    let identity = facts
        .iter()
        .find(|fact| project_relative_path(&config.project_root, &fact.path) == path);
    for name in METRICS {
        let mut row = metric(&file["summary"][name], name, Some(&path))?;
        row.module_key = Some(module_for_path(&path));
        row.module_id = identity.map(|fact| fact.module_id.clone());
        row.package_name = identity.map(|fact| fact.package_name.clone());
        row.target_name = identity.map(|fact| fact.target_name.clone());
        metrics.push(row);
    }
    lines.extend(
        line_hits(&file["segments"])?
            .into_iter()
            .map(|(line, covered)| CoverageLine {
                path: path.clone(),
                line,
                covered,
            }),
    );
    Ok(true)
}

fn line_hits(segments: &Value) -> std::result::Result<Vec<(u64, bool)>, String> {
    let segments = segments
        .as_array()
        .ok_or_else(|| "cargo llvm-cov omitted file coverage segments".to_string())?;
    let mut lines = std::collections::BTreeMap::<u64, bool>::new();
    for segment in segments {
        let Some(values) = segment.as_array() else {
            continue;
        };
        let (Some(line), Some(count), Some(has_count)) = (
            values.first().and_then(Value::as_u64),
            values.get(2).and_then(Value::as_u64),
            values.get(3).and_then(Value::as_bool),
        ) else {
            continue;
        };
        if has_count {
            lines
                .entry(line)
                .and_modify(|covered| *covered |= count > 0)
                .or_insert(count > 0);
        }
    }
    Ok(lines.into_iter().collect())
}

fn metric(
    value: &Value,
    name: &str,
    path: Option<&str>,
) -> std::result::Result<CoverageMetric, String> {
    let count = value["count"]
        .as_u64()
        .ok_or_else(|| format!("cargo llvm-cov omitted the {name} count"))?;
    let covered = value["covered"]
        .as_u64()
        .ok_or_else(|| format!("cargo llvm-cov omitted the covered {name} count"))?;
    if covered > count {
        return Err(format!(
            "cargo llvm-cov reported {covered} covered {name} out of {count}"
        ));
    }
    let available = name != "branches" || count > 0;
    Ok(CoverageMetric {
        path: path.map(str::to_string),
        module_key: None,
        module_id: None,
        package_name: None,
        target_name: None,
        metric: name.into(),
        count,
        covered,
        percent: available.then(|| {
            if count == 0 {
                100.0
            } else {
                round2(covered as f64 / count as f64 * 100.0)
            }
        }),
        available,
    })
}

fn unavailable(reason: &str, field: &str) -> Produced {
    let mut missing = Vec::new();
    let mut unsupported = Vec::new();
    if field == "missing_input" {
        missing.push(reason.to_string());
    } else {
        unsupported.push(reason.to_string());
    }
    Produced::rows_with_confidence(
        Rows::default(),
        json!({
            "complete": false,
            "partial": true,
            "confidence_scope": "dynamic_coverage",
            "required_inputs": ["cargo_llvm_cov", "successful_test_run"],
            "observed_inputs": {"cargo_llvm_cov": field != "missing_input", "covered_rust_files": 0},
            "missing_input": missing,
            "stale_input": [],
            "unsupported_pattern": unsupported,
        }),
    )
}

/// Coverage published in this run (or earlier), for dependent producers.
pub(crate) struct Stored {
    pub(crate) state: InputState,
    /// Per-file `lines` metrics.
    pub(crate) files: Vec<CoverageMetric>,
    pub(crate) lines: Vec<CoverageLine>,
}

impl Stored {
    pub(crate) fn load(evidence: &Transaction<'_>, fingerprint: &Value) -> Self {
        let digest = fingerprint["digest"].as_str().unwrap_or_default();
        let state = crate::evidence::state_in(evidence, "coverage", digest);
        let usable = state.status == InputStatus::Available;
        Self {
            files: usable
                .then(|| evidence.rows::<CoverageMetric>("coverage").ok())
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .filter(|row| row.path.is_some() && row.metric == "lines")
                .collect(),
            lines: usable
                .then(|| evidence.rows::<CoverageLine>("coverage").ok())
                .flatten()
                .unwrap_or_default(),
            state,
        }
    }

    pub(crate) fn available(&self) -> bool {
        self.state.status == InputStatus::Available
    }

    /// Line coverage of the lines `ranges` changed, per project-relative
    /// path, from stored evidence matching the `current` inputs.
    pub(crate) fn changed_lines(
        config: &LensConfig,
        ranges: &BTreeMap<String, Vec<[u64; 2]>>,
        current: &Value,
    ) -> Value {
        let stored = crate::store::Store::open(&config.output_dir)
            .map_err(|_| "evidence database is unavailable")
            .and_then(|store| {
                store
                    .scratch(|evidence| Ok(Self::load(evidence, current)))
                    .map_err(|_| "coverage evidence is unreadable")
            });
        let coverage = match stored {
            Ok(coverage) => coverage,
            Err(reason) => return json!({"status": "unavailable", "reason": reason}),
        };
        let unusable = match coverage.state.status {
            InputStatus::Available => None,
            InputStatus::Stale => {
                Some(("stale", "coverage inputs do not match the current source"))
            }
            InputStatus::Missing => Some(("unavailable", "coverage has not been measured")),
            _ => Some(("partial", "coverage measurement is incomplete")),
        };
        if let Some((status, reason)) = unusable {
            return json!({"status": status, "reason": reason});
        }
        let changed = |line: &&CoverageLine| {
            ranges.get(&line.path).is_some_and(|ranges| {
                ranges
                    .iter()
                    .any(|[start, end]| (*start..=*end).contains(&line.line))
            })
        };
        let (executable, covered) = coverage
            .lines
            .iter()
            .filter(changed)
            .fold((0u64, 0u64), |(total, covered), line| {
                (total + 1, covered + u64::from(line.covered))
            });
        json!({
            "status": "observed",
            "changed_executable_lines": executable,
            "changed_covered_lines": covered,
            "changed_line_coverage_percent": (executable > 0)
                .then(|| round2(covered as f64 / executable as f64 * 100.0)),
            "source": "cargo_llvm_cov_changed_lines",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{coverage_file, metric};
    use crate::config::LensConfig;
    use crate::facts::FileFacts;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn stale_or_partial_coverage_is_not_attributed() -> anyhow::Result<()> {
        let (root, config) = crate::test_support::source_project(Some("pub fn value() {}"))?;
        let snapshot = crate::measurement::InputSnapshot::capture(&config);
        let mut rows = crate::measurement::Rows::default();
        rows.add(vec![crate::schema::CoverageLine {
            path: "src/lib.rs".into(),
            line: 1,
            covered: true,
        }]);
        let publish = |complete: bool, rows: crate::measurement::Rows| -> anyhow::Result<()> {
            let confidence = serde_json::json!({"complete": complete, "partial": !complete});
            crate::store::Store::open(&config.output_dir)?.transaction(|tx| {
                crate::measurement::publish_in(
                    tx,
                    &config,
                    &snapshot,
                    &crate::measurement::Publication::rows("coverage".into(), confidence, rows),
                )
            })
        };
        publish(true, rows)?;
        let store = crate::store::Store::open(&config.output_dir)?;
        let read = |fingerprint: &serde_json::Value| {
            store.scratch(|tx| Ok(super::Stored::load(tx, fingerprint)))
        };
        let fresh = read(&snapshot.fingerprint)?;
        assert!(fresh.available());
        assert_eq!(fresh.lines.len(), 1);
        std::fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
        let stale = read(&config.input_fingerprint())?;
        assert!(!stale.available());
        assert!(stale.lines.is_empty());
        publish(false, crate::measurement::Rows::default())?;
        assert!(!read(&snapshot.fingerprint)?.available());
        Ok(())
    }

    #[test]
    fn parses_llvm_coverage_metrics() -> anyhow::Result<()> {
        let config = LensConfig::test_config("demo", Path::new("/project"));
        let mut fact = FileFacts::test_fact("/project/src/domain.rs", "domain");
        fact.module_id = "demo::demo::domain".to_string();
        let (mut metrics, mut lines) = (Vec::new(), Vec::new());
        let included = coverage_file(
            &config,
            &json!({
                "filename": "/project/src/domain.rs",
                "segments": [[1, 1, 1, true, true, false], [2, 1, 0, true, true, false]],
                "summary": {
                    "lines": {"count": 10, "covered": 8, "percent": 80.0},
                    "regions": {"count": 12, "covered": 9, "percent": 75.0},
                    "functions": {"count": 2, "covered": 2, "percent": 100.0},
                    "branches": {"count": 4, "covered": 2, "percent": 50.0}
                }
            }),
            &[fact],
            &mut metrics,
            &mut lines,
        )
        .map_err(anyhow::Error::msg)?;
        assert!(included);
        let line_metric = &metrics[0];
        assert_eq!(line_metric.metric, "lines");
        assert_eq!(line_metric.module_key.as_deref(), Some("domain"));
        assert_eq!(line_metric.percent, Some(80.0));
        assert_eq!(line_metric.module_id.as_deref(), Some("demo::demo::domain"));
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.line, line.covered))
                .collect::<Vec<_>>(),
            vec![(1, true), (2, false)]
        );
        let branches = metric(&json!({"count": 0, "covered": 0}), "branches", None)
            .map_err(anyhow::Error::msg)?;
        assert!(!branches.available);
        assert_eq!(branches.percent, None);
        Ok(())
    }
}
