use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::OnceLock;

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, run};
use crate::config::LensConfig;
mod project;
use project::{project_evidence, skipped_check};
mod optional;
use optional::{
    feature_matrix_check, fuzz_checks, miri_check, sanitizer_checks, semver_check,
    supply_chain_checks, unused_dependencies_check,
};

mod flakiness;
mod lint_profile;
mod mutation;

fn behavior_confidence(scope: &str, reasons: &[String]) -> Value {
    crate::measurement::evidence_confidence(
        scope,
        &["fresh_structured_execution_results"],
        reasons,
        &[],
    )
}

/// The fast tier, run by every `verify` and `enforce`. `tests` observes the
/// test suite between the two checks it is given, returning the outcome and
/// how it was observed.
pub(super) fn produce(
    config: &LensConfig,
    context: &crate::facts::RunContext,
    tests: impl FnOnce([&'static str; 2]) -> Result<(CommandOutcome, Value)>,
) -> Result<Value> {
    let mut checks = official_checks(config, context, tests)?;
    checks.extend(supply_chain_checks(config));
    checks.extend([
        unused_dependencies_check(config),
        semver_check(config),
        feature_matrix_check(config),
    ]);
    checks.extend(project_evidence(config));
    checks.extend(crate::toolchain::quality_checks(
        &context.snapshot.toolchain,
    ));
    report(context, checks, "verified_practices", None)
}

/// The slow tier. Records the Git revision it ran at, so adoption can
/// measure how much the project has changed since.
pub(super) fn produce_slow(
    config: &LensConfig,
    context: &crate::facts::RunContext,
) -> Result<Value> {
    let mut checks = vec![
        mutation::check(config),
        flakiness::check(config),
        miri_check(config),
    ];
    checks.extend(fuzz_checks(config));
    checks.extend(sanitizer_checks(config));
    report(
        context,
        checks,
        "verified_slow_practices",
        crate::command_runner::git_revision(&config.project_root),
    )
}

fn report(
    context: &crate::facts::RunContext,
    checks: Vec<Value>,
    scope: &str,
    revision: Option<String>,
) -> Result<Value> {
    let tally = Tally::of(&checks);
    let complete = tally.unavailable == 0 && tally.incomplete_metrics == 0;
    let rules = |keep: fn(&Value) -> bool| {
        checks
            .iter()
            .filter(|check| keep(check))
            .filter_map(|check| check["rule_id"].as_str())
            .collect::<Vec<_>>()
    };
    let mut report = json!({
        "version": 2,
        "profile": "baseline",
        "lint_profile": checks.iter().find_map(|check| check.get("lint_profile").map(|profile| profile["identity"].clone())),
        "toolchain": crate::toolchain::as_json(&context.snapshot.toolchain),
        "summary": {
            "check_count": checks.len(),
            "diagnostic_count": distinct_diagnostics(&checks),
            "passed": tally.passed,
            "failed_errors": tally.failed_errors,
            "failed_warnings": tally.failed_warnings,
            "unavailable": tally.unavailable,
            "skipped": tally.skipped,
            "conformant": tally.failed_errors == 0 && complete,
        },
        "measurement_confidence": {
            "complete": complete,
            "partial": !complete,
            "confidence_scope": scope,
            "required_inputs": ["cargo", "rustfmt", "clippy", "rustdoc"],
            "observed_inputs": {"completed_checks": tally.passed + tally.failed_errors + tally.failed_warnings},
            "missing_input": rules(|check| check["status"] == "unavailable" || incomplete_metrics(check)),
            "stale_input": [],
            "unsupported_pattern": rules(|check| check["status"] == "timed-out"),
        }
    });
    if let Some(revision) = revision {
        report["measurement_confidence"]["observed_inputs"]["git_revision"] = json!(revision);
    }
    report["checks"] = Value::Array(checks);
    Ok(report)
}

/// Check outcomes counted for the practices summary.
struct Tally {
    passed: usize,
    failed_errors: usize,
    failed_warnings: usize,
    unavailable: usize,
    skipped: usize,
    incomplete_metrics: usize,
}

impl Tally {
    fn of(checks: &[Value]) -> Self {
        let status = |wanted: &str| {
            checks
                .iter()
                .filter(|check| check["status"] == wanted)
                .count()
        };
        Self {
            passed: status("passed"),
            failed_errors: count(checks, "failed", "error"),
            failed_warnings: count(checks, "failed", "warning"),
            unavailable: status("unavailable") + status("timed-out"),
            skipped: status("skipped"),
            incomplete_metrics: checks
                .iter()
                .filter(|check| incomplete_metrics(check))
                .count(),
        }
    }
}

fn incomplete_metrics(check: &Value) -> bool {
    check["metrics"]["measurement_confidence"]["complete"] == false
}

/// Diagnostics counted once each, however many checks reported them.
fn distinct_diagnostics(checks: &[Value]) -> usize {
    checks
        .iter()
        .flat_map(|check| check["diagnostics"].as_array().into_iter().flatten())
        .filter_map(|diagnostic| {
            serde_json::to_string(&json!({
                "rule_id": diagnostic["rule_id"],
                "message": diagnostic["message"],
                "path": diagnostic["path"],
                "line": diagnostic["line"],
                "column": diagnostic["column"],
            }))
            .ok()
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

fn official_checks(
    config: &LensConfig,
    context: &crate::facts::RunContext,
    tests: impl FnOnce([&'static str; 2]) -> Result<(CommandOutcome, Value)>,
) -> Result<Vec<Value>> {
    let mut check_args = scoped_args(config, "check", true, false);
    check_args.push("--message-format=json".to_string());
    let mut clippy_args = scoped_args(config, "clippy", true, false);
    clippy_args.extend([
        "--message-format=json".to_string(),
        "--".to_string(),
        "-D".to_string(),
        "warnings".to_string(),
    ]);
    let mut checks = vec![
        cargo_check(
            config,
            "rust.official.rustfmt",
            "Formatting matches rustfmt",
            ["fmt", "--all", "--", "--check"]
                .map(str::to_string)
                .to_vec(),
            "https://github.com/rust-lang/rustfmt",
            BTreeMap::new(),
        ),
        cargo_check(
            config,
            "rust.official.cargo-check",
            "All configured targets compile",
            check_args,
            "https://doc.rust-lang.org/cargo/commands/cargo-check.html",
            BTreeMap::new(),
        ),
        cargo_check(
            config,
            "rust.official.clippy",
            "Clippy reports no warnings",
            clippy_args,
            "https://doc.rust-lang.org/clippy/",
            BTreeMap::new(),
        ),
    ];
    let checkpoints = [
        "before the practices test run",
        "after the practices test run",
    ];
    // The correctness run executes the same command; one process shares it,
    // and a passed observation of an earlier command may stand for it.
    let (outcome, observation) = tests(checkpoints)?;
    let mut tests = outcome_check(
        "rust.official.tests",
        "Cargo tests pass for all configured targets",
        "https://doc.rust-lang.org/cargo/commands/cargo-test.html",
        outcome,
    );
    tests["observation"] = observation;
    checks.push(tests);
    checks.extend([
        cargo_check(
            config,
            "rust.official.doctests",
            "Rust documentation tests pass",
            scoped_args(config, "test", false, true),
            "https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html",
            BTreeMap::new(),
        ),
        cargo_check(
            config,
            "rust.official.rustdoc",
            "Rust documentation builds without warnings",
            scoped_args(config, "doc", false, false),
            "https://doc.rust-lang.org/rustdoc/",
            BTreeMap::from([("RUSTDOCFLAGS".to_string(), "-D warnings".to_string())]),
        ),
    ]);
    if let Some(check) = lint_profile::check(config, &context.source_files)? {
        checks.push(check);
    }
    Ok(checks)
}

fn cargo_check(
    config: &LensConfig,
    rule_id: &str,
    title: &str,
    arguments: Vec<String>,
    source: &str,
    environment: BTreeMap<String, String>,
) -> Value {
    let mut request = CommandRequest::in_project(config, "cargo", &arguments);
    request.environment = environment;
    outcome_check(rule_id, title, source, run(request))
}

/// The check that `outcome`, of a Cargo command, establishes.
fn outcome_check(rule_id: &str, title: &str, source: &str, mut outcome: CommandOutcome) -> Value {
    if outcome.status == CommandStatus::Failed && cargo_tool_is_unavailable(&outcome.stderr) {
        outcome.status = CommandStatus::Unavailable;
        outcome.reason =
            Some("the requested Cargo command or toolchain component is unavailable".to_string());
    }
    let diagnostics = compiler_diagnostics(&outcome.stdout);
    command_check(rule_id, title, source, outcome, diagnostics)
}

fn cargo_tool_is_unavailable(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    [
        "no such command:",
        "is not installed for the toolchain",
        "component is unavailable",
        "component 'rustfmt' is unavailable",
        "component 'clippy' is unavailable",
        "toolchain is not installed",
        "unknown proxy name",
    ]
    .iter()
    .any(|message| stderr.contains(message))
}

fn command_check(
    rule_id: &str,
    title: &str,
    source: &str,
    outcome: CommandOutcome,
    diagnostics: Vec<Value>,
) -> Value {
    let status = outcome.status.as_str();
    json!({
        "rule_id": rule_id,
        "title": title,
        "category": "verified-gate",
        "severity": "error",
        "status": status,
        "source": source,
        "tool": "cargo",
        "tool_version": cargo_version(),
        "diagnostics": diagnostics,
        "evidence": outcome,
    })
}

fn compiler_diagnostics(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-message")
        .filter_map(|message| {
            let diagnostic = &message["message"];
            let level = diagnostic["level"].as_str()?;
            if !matches!(level, "warning" | "error") {
                return None;
            }
            let code = diagnostic["code"]["code"].as_str();
            let span = diagnostic["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|span| span["is_primary"] == true)
                .or_else(|| {
                    diagnostic["spans"]
                        .as_array()
                        .and_then(|spans| spans.first())
                });
            let rule_id = compiler_rule_id(code);
            Some(json!({
                "rule_id": rule_id,
                "code": code,
                "package_id": message["package_id"],
                "cargo_target": message["target"],
                "severity": if level == "error" { "error" } else { "warning" },
                "message": diagnostic["message"],
                "rendered": diagnostic["rendered"],
                "path": span.and_then(|span| span["file_name"].as_str()),
                "line": span.and_then(|span| span["line_start"].as_u64()),
                "column": span.and_then(|span| span["column_start"].as_u64()),
            }))
        })
        .collect()
}

fn compiler_rule_id(code: Option<&str>) -> String {
    match code {
        Some(code) if let Some(clippy) = code.strip_prefix("clippy::") => {
            format!("rust.clippy.{}", clippy.replace('_', "-"))
        }
        Some(code) => format!(
            "rust.compiler.{}",
            code.replace('_', "-").to_ascii_lowercase()
        ),
        None => "rust.compiler.diagnostic".to_string(),
    }
}

/// The Cargo version that labels practice checks, asked once per process
/// within the default command bound, so a late answer is still recorded.
fn cargo_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            crate::command_runner::checked_output(
                Command::new("cargo").arg("--version"),
                crate::command_runner::DEFAULT_TIMEOUT,
            )
            .ok()
            .map(|output| output.stdout.trim().to_string())
            .unwrap_or_else(|| "unavailable".to_string())
        })
        .as_str()
}

fn scoped_args(
    config: &LensConfig,
    command: &str,
    include_targets: bool,
    doc_tests: bool,
) -> Vec<String> {
    config
        .verification
        .cargo_arguments(command, include_targets, doc_tests)
}

fn count(checks: &[Value], status: &str, severity: &str) -> usize {
    checks
        .iter()
        .filter(|check| check["status"] == status && check["severity"] == severity)
        .count()
}
