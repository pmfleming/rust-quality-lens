use crate::config::LensConfig;
use crate::facts::FileFacts;
use crate::facts::RunContext;
use crate::measurement::{Publication, Rows, publish_in};
use crate::producers::produce_measurement;
use crate::schema::{ReviewChange, ReviewEntrypoint, ReviewFile, ReviewFindingId, ReviewRun};
use crate::tool::MeasureTool;
use crate::util::{absolutize, normalize_slashes, project_relative_path as relative_path};
use anyhow::{Context, Result};
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod comparison;
mod diff;
#[cfg(test)]
mod tests;

const REVIEW_TOOLS: &[MeasureTool] = &[
    MeasureTool::Hotspots,
    MeasureTool::FunctionRisk,
    MeasureTool::Clones,
    MeasureTool::EscapeHatches,
    MeasureTool::Reliability,
    MeasureTool::ArchitectureRules,
    MeasureTool::TestQuality,
    MeasureTool::ApiHealth,
    MeasureTool::TypeHealth,
];

/// Measures the review tools and stores the change scope under `review`
/// and each tool's rows for the changed files under `review:<tool>`, in
/// the same tables as published evidence, which it never replaces.
pub(crate) fn run_review(
    config: LensConfig,
    changed_since: Option<String>,
    diff_file: Option<PathBuf>,
) -> Result<PathBuf> {
    fs::create_dir_all(&config.output_dir)?;
    let _output_lock = crate::util::lock_file(&config.output_dir.join("rqlens"))?;
    let diff = review_diff(&config.project_root, changed_since.as_deref(), &diff_file)?;
    let scope = diff::parse(&diff)?;
    let changed_files = scope
        .paths
        .iter()
        .map(|path| absolutize(config.project_root.join(path)))
        .collect::<Vec<_>>();
    let context = RunContext::new(&config, REVIEW_TOOLS)?;
    // Include non-Rust policy/requirement changes in the scope as well.
    let changed_keys = changed_files.iter().map(path_key).collect::<HashSet<_>>();
    let mut scope_rows = scope_rows(&config, &context, &scope, &changed_files, &changed_keys);
    let coverage = changed_line_coverage(&config, &scope.additions, &context.snapshot.fingerprint);
    let store = crate::store::Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        let measured = measure_tools(transaction, &config, &context, &changed_keys)?;
        context.snapshot.ensure_unchanged(&config)?;
        let run = ReviewRun {
            changed_since: changed_since.clone(),
            diff_file: diff_file.as_ref().map(normalize_slashes),
            analysis_identity: comparison::analysis_identity(&config),
            snapshot_complete: measured.complete,
            coverage_status: coverage["status"].as_str().unwrap_or_default().into(),
            coverage_reason: coverage["reason"].as_str().map(String::from),
            changed_executable_lines: coverage["changed_executable_lines"].as_u64(),
            changed_covered_lines: coverage["changed_covered_lines"].as_u64(),
            changed_line_coverage_percent: coverage["changed_line_coverage_percent"].as_f64(),
        };
        scope_rows.add(vec![run]).add(
            measured
                .finding_ids
                .into_iter()
                .map(|finding_id| ReviewFindingId { finding_id })
                .collect::<Vec<_>>(),
        );
        let confidence = json!({"complete": measured.complete, "partial": !measured.complete,
            "confidence_scope": "changed_files"});
        std::iter::once(Publication::rows("review".into(), confidence, scope_rows))
            .chain(measured.publications)
            .try_for_each(|publication| {
                publish_in(transaction, &config, &context.snapshot, &publication)
            })
    })?;
    Ok(store.path().to_path_buf())
}

/// Changed files, line ranges and entrypoints.
fn scope_rows(
    config: &LensConfig,
    context: &RunContext,
    scope: &diff::DiffScope,
    changed_files: &[PathBuf],
    changed_keys: &HashSet<String>,
) -> Rows {
    let mut rows = Rows::default();
    rows.add(
        changed_files
            .iter()
            .map(|path| ReviewFile {
                path: relative_path(&config.project_root, path),
                measured: path.extension().is_some_and(|ext| ext == "rs") && path.exists(),
            })
            .collect::<Vec<_>>(),
    )
    .add(
        scope
            .additions
            .iter()
            .flat_map(|(path, ranges)| {
                ranges.iter().map(move |range| ReviewChange {
                    path: path.clone(),
                    start_line: range[0],
                    end_line: range[1],
                })
            })
            .collect::<Vec<_>>(),
    )
    .add(review_entrypoints(
        &config.project_root,
        &context.source_facts,
        &context.correctness_facts,
        changed_keys,
    ));
    rows
}

/// The reviewed tools' rows for the changed files, and the snapshot's
/// finding IDs and completeness over every row.
struct Measured {
    complete: bool,
    finding_ids: BTreeSet<String>,
    publications: Vec<Publication>,
}

fn measure_tools(
    transaction: &crate::store::Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    changed_keys: &HashSet<String>,
) -> Result<Measured> {
    let mut measured = Measured {
        complete: context.source_confidence()["complete"] == true
            && context.type_confidence()["complete"] == true
            && context.correctness_confidence()["complete"] == true
            && context.identity_resolution.complete
            && context.snapshot.fingerprint["complete"] == true,
        finding_ids: BTreeSet::new(),
        publications: Vec::new(),
    };
    for tool in REVIEW_TOOLS {
        let produced = produce_measurement(tool, config, context, transaction)?;
        for publication in
            crate::commands::project::measure::publications(tool, config, context, produced)?
        {
            let confidence = publication.confidence.clone().unwrap_or_default();
            measured.complete &= confidence["complete"] != false;
            let mut rows = publication.rows;
            if let Some((file, document)) = &publication.document {
                rows.extend(crate::findings::rows::projected_rows(
                    config, file, document,
                ));
            }
            comparison::collect_ids(&rows.json(), &mut measured.finding_ids);
            rows.retain(&|row| row_matches_changed_file(&config.project_root, row, changed_keys));
            measured.publications.push(Publication::rows(
                format!("review:{}", tool.name()),
                confidence,
                rows,
            ));
        }
    }
    Ok(measured)
}

fn review_entrypoints(
    project_root: &Path,
    source_facts: &[FileFacts],
    correctness_facts: &[FileFacts],
    measured_files: &HashSet<String>,
) -> Vec<ReviewEntrypoint> {
    let mut seen = HashSet::new();
    source_facts
        .iter()
        .chain(correctness_facts)
        .filter(|fact| fact.is_entrypoint)
        .filter(|fact| measured_files.contains(&payload_path_key(project_root, &fact.path)))
        .filter(|fact| seen.insert(payload_path_key(project_root, &fact.path)))
        .filter_map(|fact| {
            Some(ReviewEntrypoint {
                path: relative_path(project_root, &fact.path),
                module_key: fact.module_key.clone(),
                target_kind: fact.target_kind.clone(),
                entrypoint_kind: fact.entrypoint_kind.clone()?,
            })
        })
        .collect()
}

fn review_diff(
    project_root: &Path,
    changed_since: Option<&str>,
    diff_file: &Option<PathBuf>,
) -> Result<String> {
    if let Some(diff_file) = diff_file {
        return fs::read_to_string(diff_file)
            .with_context(|| format!("reading diff file {}", diff_file.display()));
    }
    git_diff(project_root, changed_since.unwrap_or("HEAD"))
}

fn git_diff(project_root: &Path, base: &str) -> Result<String> {
    let output = crate::command_runner::checked_output(
        Command::new("git")
            .args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--unified=0",
                base,
                "--",
            ])
            .current_dir(project_root),
        std::time::Duration::from_secs(30),
    )
    .with_context(|| format!("running git diff from {}", project_root.display()))?;
    Ok(output.stdout)
}

fn changed_line_coverage(
    config: &LensConfig,
    ranges: &std::collections::BTreeMap<String, Vec<[u64; 2]>>,
    current: &serde_json::Value,
) -> serde_json::Value {
    let Ok(store) = crate::store::Store::open(&config.output_dir) else {
        return serde_json::json!({"status": "unavailable", "reason": "evidence database is unavailable"});
    };
    let Ok(coverage) =
        store.scratch(|evidence| Ok(crate::producers::coverage::Stored::load(evidence, current)))
    else {
        return serde_json::json!({"status": "unavailable", "reason": "coverage evidence is unreadable"});
    };
    use crate::contracts::InputStatus;
    match coverage.state.status {
        InputStatus::Available => {}
        InputStatus::Stale => {
            return serde_json::json!({"status": "stale", "reason": "coverage inputs do not match the current source"});
        }
        InputStatus::Missing => {
            return serde_json::json!({"status": "unavailable", "reason": "coverage has not been measured"});
        }
        _ => {
            return serde_json::json!({"status": "partial", "reason": "coverage measurement is incomplete"});
        }
    }
    let (executable, covered) = coverage
        .lines
        .iter()
        .filter(|line| {
            ranges.get(&line.path).is_some_and(|ranges| {
                ranges
                    .iter()
                    .any(|range| (range[0]..=range[1]).contains(&line.line))
            })
        })
        .fold((0u64, 0u64), |(total, covered), line| {
            (total + 1, covered + u64::from(line.covered))
        });
    serde_json::json!({
        "status": "observed",
        "changed_executable_lines": executable,
        "changed_covered_lines": covered,
        "changed_line_coverage_percent": if executable == 0 { serde_json::Value::Null } else { serde_json::Value::from(crate::util::round2(covered as f64 / executable as f64 * 100.0)) },
        "source": "cargo_llvm_cov_changed_lines",
    })
}

fn row_matches_changed_file(
    project_root: &Path,
    row: &serde_json::Value,
    measured_files: &HashSet<String>,
) -> bool {
    for key in ["path", "name", "file_path"] {
        if row
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| measured_files.contains(&payload_path_key(project_root, path)))
        {
            return true;
        }
    }
    row.get("instances")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|instances| {
            instances.iter().any(|instance| {
                instance
                    .get("file_path")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|path| {
                        measured_files.contains(&payload_path_key(project_root, path))
                    })
            })
        })
}

fn payload_path_key(project_root: &Path, path: &str) -> String {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path_key(path)
    } else {
        path_key(project_root.join(path))
    }
}

fn path_key(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    let absolute = absolutize(path);
    let canonical = fs::canonicalize(&absolute).unwrap_or(absolute);
    let key = normalize_slashes(canonical);
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}
