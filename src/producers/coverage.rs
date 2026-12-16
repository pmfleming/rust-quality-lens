//! Line, region, function and branch coverage from cargo-llvm-cov.
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, run as run_command};
use crate::config::LensConfig;
use crate::facts::{FileFacts, RunContext};
use crate::measurement::{Produced, Rows, module_for_path};
use crate::schema::LINE_MODEL;
use crate::schema::{CoverageLine, CoverageMetric};
use crate::util::{project_relative_path, round2};

mod build;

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
    let version = match require_coverage_tool(config) {
        Ok(version) => version,
        Err(reason) => return Ok(unavailable(&reason, "missing_input")),
    };
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("coverage.json");
    let executed =
        context
            .snapshot
            .around(config, ["before coverage", "after coverage"], || {
                execute_coverage(config, context, &path, &version)
            })?;
    let produced = executed.and_then(|(outcome, kept)| {
        let produced = project_coverage(config, &context.source_facts, &path, kept)?;
        // The same run observed the tests: correctness-run may use it.
        context.tests.offer_instrumented(outcome);
        Ok(produced)
    });
    Ok(produced.unwrap_or_else(|reason| unavailable(&reason, "unsupported_pattern")))
}

/// The installed cargo-llvm-cov's version line.
fn require_coverage_tool(config: &LensConfig) -> std::result::Result<String, String> {
    let arguments = ["llvm-cov", "--version"].map(str::to_string);
    let mut request = CommandRequest::new("cargo", &arguments, &config.project_root);
    request.timeout = Duration::from_secs(30);
    let outcome = run_command(request);
    if outcome.status == CommandStatus::Passed {
        Ok(outcome.stdout.trim().to_string())
    } else {
        Err(outcome
            .reason
            .unwrap_or_else(|| "cargo-llvm-cov is not installed".to_string()))
    }
}

/// Rows from the export at `output_path`; `kept` says whether the run kept
/// the previous run's instrumented build (`build`).
fn project_coverage(
    config: &LensConfig,
    facts: &[FileFacts],
    output_path: &std::path::Path,
    kept: bool,
) -> std::result::Result<Produced, String> {
    let data = read_coverage_data(output_path)?;
    let mut metrics = Vec::new();
    let mut lines = Vec::new();
    let mut file_count = 0;
    for file in data["files"]
        .as_array()
        .ok_or_else(|| "cargo llvm-cov output did not contain file coverage".to_string())?
    {
        if coverage_file(config, file, facts, &mut metrics, &mut lines)? {
            file_count += 1;
        }
    }
    if file_count == 0 && !facts.is_empty() {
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
            "observed_inputs": {"cargo_llvm_cov": true, "covered_rust_files": file_count, "line_model": LINE_MODEL,
                "instrumented_build": if kept { "kept" } else { "rebuilt" }},
            "missing_input": [],
            "stale_input": [],
            "unsupported_pattern": [],
        }),
    ))
}

/// Runs `cargo llvm-cov` into `output_path`, keeping the previous run's
/// instrumented build when [`build::Build::keep`] allows it and reuse is
/// allowed; returns the outcome and whether the build was kept.
fn execute_coverage(
    config: &LensConfig,
    context: &RunContext,
    output_path: &std::path::Path,
    version: &str,
) -> std::result::Result<(CommandOutcome, bool), String> {
    let mut selection = config.verification.cargo_scope_arguments(true);
    config
        .verification
        .append_test_harness_arguments(&mut selection);
    let build = build::Build::new(config, context, &selection, version);
    let kept = context.reuse_allowed() && build.keep() && clean_profiles(config);
    build.start();
    let mut arguments = vec!["llvm-cov".to_string()];
    if kept {
        arguments.push("--no-clean".to_string());
    }
    arguments.extend(["--json", "--output-path"].map(str::to_string));
    arguments.push(output_path.to_string_lossy().to_string());
    arguments.extend(selection);
    let request = CommandRequest::in_project(config, "cargo", &arguments);
    let outcome = run_command(request);
    if outcome.status == CommandStatus::Passed {
        build.complete();
        Ok((outcome, kept))
    } else {
        Err(format!(
            "cargo llvm-cov failed: {} {}",
            outcome.stdout_tail, outcome.stderr_tail
        ))
    }
}

/// Removes the profiles earlier runs left (`cargo llvm-cov clean
/// --profraw-only`), keeping the build; false when that failed.
fn clean_profiles(config: &LensConfig) -> bool {
    let arguments = ["llvm-cov", "clean", "--profraw-only"].map(str::to_string);
    let request = CommandRequest::in_project(config, "cargo", &arguments);
    let outcome = run_command(request);
    outcome.status == CommandStatus::Passed && outcome.completed()
}

fn read_coverage_data(output_path: &std::path::Path) -> std::result::Result<Value, String> {
    let bytes = std::fs::read(output_path)
        .map_err(|error| format!("cargo llvm-cov did not write valid output: {error}"))?;
    let mut export: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("cargo llvm-cov output was not valid JSON: {error}"))?;
    export
        .get_mut("data")
        .and_then(Value::as_array_mut)
        .and_then(|data| data.first_mut())
        .map(Value::take)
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
    let absolute = config.project_root.join(filename);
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

// llvm-cov segments mark transitions at (line, column), not one hit per line.
#[derive(Deserialize)]
struct Segment {
    line: u64,
    column: u64,
    count: u64,
    has_count: bool,
    entry: bool,
    gap: bool,
}

fn line_hits(segments: &Value) -> std::result::Result<Vec<(u64, bool)>, String> {
    // The JSON exporter represents these fields as a six-element sequence.
    let segments = Vec::<Segment>::deserialize(segments)
        .map_err(|error| format!("invalid llvm-cov segments: {error}"))?;
    let position = |segment: &Segment| (segment.line, segment.column);
    if segments.first().is_some_and(|segment| segment.line == 0)
        || segments
            .windows(2)
            .any(|pair| position(&pair[0]) >= position(&pair[1]))
    {
        return Err("llvm-cov segments are out of source order".into());
    }

    let mut lines = Vec::new();
    let mut wrapped = None;
    for group in segments.chunk_by(|a, b| a.line == b.line) {
        if let [first, ..] = group {
            append_hits(&mut lines, wrapped, first, group);
            wrapped = group.last();
        }
    }
    Ok(lines)
}

// LLVM carries the last segment across line boundaries. A skipped region can
// suppress that count and a gap entry maps the line without adding its count.
fn append_hits(
    lines: &mut Vec<(u64, bool)>,
    wrapped: Option<&Segment>,
    first: &Segment,
    group: &[Segment],
) {
    let line = first.line;
    if let Some(previous) = wrapped.filter(|segment| segment.has_count) {
        lines.extend((previous.line + 1..line).map(|line| (line, previous.count > 0)));
    }
    let mut entries = group
        .iter()
        .filter(|segment| segment.has_count && segment.entry)
        .peekable();
    let carried =
        wrapped.is_some_and(|segment| segment.has_count) && (first.has_count || !first.entry);
    if carried || entries.peek().is_some() {
        let covered = wrapped.is_some_and(|segment| segment.count > 0)
            || entries.any(|segment| !segment.gap && segment.count > 0);
        lines.push((line, covered));
    }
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

#[cfg(test)]
mod tests {
    use super::{LINE_MODEL, Produced, line_hits, project_coverage};
    use crate::config::LensConfig;
    use crate::facts::FileFacts;
    use serde_json::json;
    use std::path::Path;

    /// A cargo-llvm-cov report for `/project/src/domain.rs`, plus files
    /// outside the measured scope.
    fn report() -> serde_json::Value {
        let summary = json!({
            "lines": {"count": 6, "covered": 3, "percent": 50.0},
            "regions": {"count": 12, "covered": 9, "percent": 75.0},
            "functions": {"count": 2, "covered": 2, "percent": 100.0},
            "branches": {"count": 0, "covered": 0}
        });
        let segments = json!([
            [1, 1, 1, true, true, false],
            [4, 1, 0, false, true, false],
            [6, 1, 0, true, true, false],
            [6, 2, 9, true, true, true],
            [6, 3, 0, true, false, false],
            [8, 2, 0, false, false, false]
        ]);
        json!({"data": [{"totals": summary, "files": [
            {"filename": "/project/src/domain.rs", "segments": segments, "summary": summary},
            {"filename": "/project/non-source.toml"},
            {"filename": "/other/src/domain.rs"}
        ]}]})
    }

    /// Projects `contents` (no file when none) as the coverage report of
    /// the fixture file `/project/src/domain.rs`.
    fn projected(contents: Option<&str>) -> anyhow::Result<Produced> {
        let config = LensConfig::test_config("demo", Path::new("/project"));
        let mut fact = FileFacts::test_fact("/project/src/domain.rs", "domain");
        fact.module_id = "demo::demo::domain".to_string();
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("report.json");
        if let Some(contents) = contents {
            std::fs::write(&path, contents)?;
        }
        project_coverage(&config, std::slice::from_ref(&fact), &path, false)
            .map_err(anyhow::Error::msg)
    }

    #[test]
    fn unusable_reports_and_segments_are_errors() {
        let mut empty = report();
        empty["data"][0]["files"] = json!([]);
        let empty = empty.to_string();
        for (contents, problem) in [
            (None, "missing report"),
            (Some("{"), "malformed report"),
            (Some("[]"), "missing data set"),
            (Some(empty.as_str()), "no Rust files for a nonempty scope"),
        ] {
            assert!(projected(contents).is_err(), "{problem}");
        }
        assert!(line_hits(&json!([[1, 1, 0, true]])).is_err());
        let unordered = json!([[2, 1, 0, true, true, false], [1, 1, 0, true, true, false]]);
        assert!(line_hits(&unordered).is_err());
    }

    #[test]
    fn parses_llvm_coverage_metrics() -> anyhow::Result<()> {
        let Produced::Rows(output) = projected(Some(&report().to_string()))? else {
            anyhow::bail!("coverage did not return typed rows");
        };
        let model = &output.confidence.unwrap_or_default()["observed_inputs"]["line_model"];
        assert_eq!(model, LINE_MODEL);
        let rows = output.rows.json();
        let metrics = &rows["coverage_metric"];
        let line_metric = &metrics[0];
        assert_eq!(line_metric["metric"], "lines");
        assert_eq!(line_metric["module_key"], "domain");
        assert_eq!(line_metric["module_id"], "demo::demo::domain");
        assert_eq!(line_metric["percent"], 50.0);
        assert!(metrics[4]["path"].is_null(), "workspace totals");
        assert_eq!(metrics[3]["available"], false);
        assert!(metrics[3]["percent"].is_null());
        let lines = rows["coverage_line"].as_array().into_iter().flatten();
        let covered = lines.map(|row| (row["line"].as_u64(), row["covered"] == true));
        let expected = [
            (1, true),
            (2, true),
            (3, true),
            (6, false),
            (7, false),
            (8, false),
        ];
        let expected = expected.map(|(line, covered)| (Some(line), covered));
        assert_eq!(covered.collect::<Vec<_>>(), expected);
        Ok(())
    }
}
