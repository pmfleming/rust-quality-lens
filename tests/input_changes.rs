//! A measurement whose inputs change fails, naming the changed files, a
//! change made before an expensive test or coverage run stops the run before
//! that child process starts, and `enforce` starts the test command once for
//! both tools that use it, between checks of the inputs.
#![cfg(unix)]
#[path = "support/project.rs"]
pub mod project;
use anyhow::{Context, Result};
use project::Project;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

/// Stands in for Cargo: logs every call, writes `src/added.rs` when a call
/// starts with `$FAKE_TRIGGER`, answers the expensive subcommands at once
/// and hands everything else (metadata, versions, helper builds) to Cargo.
const FAKE_CARGO: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case "$*" in
  "$FAKE_TRIGGER"*) printf 'pub fn added() {}\n' > "$FAKE_WRITE" ;;
esac
case "$1 $2" in
  "llvm-cov --version") echo "cargo-llvm-cov 0.0.0"; exit 0 ;;
esac
case "$1" in
  fmt|check|clippy|test|doc|llvm-cov) exit 0 ;;
esac
exec "$REAL_CARGO" "$@"
"#;

/// Stands in for Git the same way: writes `src/added.rs` when a call starts
/// with `$FAKE_GIT_TRIGGER`. A fingerprint asks Git after reading the files,
/// so a file written at its first Git call is missing from the snapshot.
const FAKE_GIT: &str = r#"#!/bin/sh
case "$*" in
  "$FAKE_GIT_TRIGGER"*) printf 'pub fn added() {}\n' > "$FAKE_WRITE" ;;
esac
exec "$REAL_GIT" "$@"
"#;

/// A trigger no call starts with.
const NO_TRIGGER: &str = "(none)";

fn real(program: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").context("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|program| program.is_file())
        .with_context(|| format!("{program} on PATH"))
}

/// A measurement of `tool` with Cargo and Git replaced; returns its output
/// and the Cargo calls it made. A file appears when a Cargo call starts with
/// `trigger`, or a Git call with what follows `git `.
struct Faked {
    output: Output,
    calls: Vec<String>,
}

fn measure(project: &Project, history: &Path, tool: &str, trigger: &str) -> Result<Faked> {
    faked(project, history, &["measure", tool], trigger)
}

/// `rqlens <args>` with Cargo and Git replaced, as [`measure`].
fn faked(project: &Project, history: &Path, args: &[&str], trigger: &str) -> Result<Faked> {
    let bin = tempfile::tempdir()?;
    for (name, script) in [("cargo", FAKE_CARGO), ("git", FAKE_GIT)] {
        let fake = bin.path().join(name);
        std::fs::write(&fake, script)?;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))?;
    }
    let (cargo_trigger, git_trigger) = match trigger.strip_prefix("git ") {
        Some(git) => (NO_TRIGGER, git),
        None => (trigger, NO_TRIGGER),
    };
    let log = bin.path().join("calls.log");
    let path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))?;
    let output = project
        .command(args)
        .env("PATH", path)
        .env("REAL_CARGO", real("cargo")?)
        .env("REAL_GIT", real("git")?)
        .env("FAKE_LOG", &log)
        .env("FAKE_TRIGGER", cargo_trigger)
        .env("FAKE_GIT_TRIGGER", git_trigger)
        .env("FAKE_WRITE", project.join("src/added.rs"))
        .env("RQLENS_RUNS_DB", history)
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .env_remove("CARGO_LLVM_COV")
        .output()?;
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    Ok(Faked {
        output,
        calls: calls.lines().map(str::to_string).collect(),
    })
}

fn assert_stopped(faked: &Faked, checkpoint: &str) {
    let stderr = String::from_utf8_lossy(&faked.output.stderr);
    assert!(!faked.output.status.success(), "{stderr}");
    assert!(
        stderr.contains("quality inputs changed during measurement")
            && stderr.contains(&format!("detected {checkpoint};"))
            && stderr
                .contains("changed files (1 added, 0 removed, 0 modified): added src/added.rs"),
        "{stderr}"
    );
}

/// Recorded input changes: (path, change, checkpoint).
fn recorded_changes(history: &Path) -> Result<Vec<serde_json::Value>> {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .env("RQLENS_RUNS_DB", history)
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .args([
            "runs",
            "query",
            "SELECT path, change, checkpoint FROM run_input_change",
        ])
        .output()?;
    anyhow::ensure!(output.status.success());
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn a_change_before_coverage_stops_the_run_before_cargo_llvm_cov_starts() -> Result<()> {
    let project = Project::library("before-coverage", "pub fn value() -> u8 { 1 }\n")?;
    let history = tempfile::tempdir()?;
    let db = history.path().join("runs.db");
    let faked = measure(&project, &db, "coverage", "llvm-cov --version")?;
    assert_stopped(&faked, "before coverage");
    assert!(faked.calls.iter().any(|call| call == "llvm-cov --version"));
    assert!(
        !faked
            .calls
            .iter()
            .any(|call| call.starts_with("llvm-cov --json")),
        "{:?}",
        faked.calls
    );
    assert_eq!(
        recorded_changes(&db)?,
        [
            serde_json::json!({"path": "src/added.rs", "change": "added",
            "checkpoint": "before coverage"})
        ]
    );
    Ok(())
}

#[test]
fn a_file_written_during_coverage_stops_the_run_when_it_ends() -> Result<()> {
    let project = Project::library("during-coverage", "pub fn value() -> u8 { 1 }\n")?;
    let history = tempfile::tempdir()?;
    let faked = measure(
        &project,
        &history.path().join("runs.db"),
        "coverage",
        "llvm-cov --json",
    )?;
    assert_stopped(&faked, "after coverage");
    Ok(())
}

#[test]
fn a_change_before_the_test_runs_stops_them_before_cargo_test_starts() -> Result<()> {
    // The practices test run follows formatting, check and Clippy; the
    // correctness run follows the snapshot, whose Git probe follows its
    // file reads, and needs no Cargo call between them when the helper is
    // current.
    for (tool, trigger, checkpoint) in [
        ("practices", "fmt", "before the practices test run"),
        ("correctness-run", "git rev-parse", "before the test run"),
    ] {
        let project = Project::library("before-tests", "pub fn value() -> u8 { 1 }\n")?;
        let history = tempfile::tempdir()?;
        let faked = measure(&project, &history.path().join("runs.db"), tool, trigger)?;
        assert_stopped(&faked, checkpoint);
        let cargo_trigger = !trigger.starts_with("git ");
        assert!(
            !cargo_trigger || faked.calls.iter().any(|call| call.starts_with(trigger)),
            "{tool}: {:?}",
            faked.calls
        );
        assert!(
            !faked.calls.iter().any(|call| call.starts_with("test")),
            "{tool}: {:?}",
            faked.calls
        );
    }
    Ok(())
}

#[test]
fn enforce_starts_the_test_command_once_for_practices_and_the_correctness_run() -> Result<()> {
    let project = Project::library("enforce-once", "pub fn value() -> u8 { 1 }\n")?;
    let history = tempfile::tempdir()?;
    let db = history.path().join("runs.db");
    let faked = faked(&project, &db, &["enforce"], NO_TRIGGER)?;
    let tests = faked
        .calls
        .iter()
        .filter(|call| call.starts_with("test ") && !call.contains("--doc"))
        .collect::<Vec<_>>();
    assert_eq!(tests.len(), 1, "{:?}", faked.calls);
    let query = |sql: &str| -> Result<Vec<serde_json::Value>> {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_rqlens"))
            .env("RQLENS_RUNS_DB", &db)
            .env(
                "RQLENS_CACHE_DIR",
                concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
            )
            .args(["runs", "query", sql])
            .output()?;
        anyhow::ensure!(output.status.success());
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let published = query(
        "SELECT tool FROM run_tool WHERE published = 1 \
         AND tool IN ('practices', 'correctness-run') ORDER BY tool",
    )?;
    assert_eq!(
        published,
        [
            serde_json::json!({"tool": "correctness-run"}),
            serde_json::json!({"tool": "practices"})
        ],
        "{}",
        String::from_utf8_lossy(&faked.output.stderr)
    );
    let reused = query("SELECT tool, detail FROM run_phase WHERE name = 'observation-reused'")?;
    assert_eq!(reused.len(), 1, "{reused:?}");
    assert_eq!(reused[0]["tool"], "correctness-run");
    assert_eq!(reused[0]["detail"], format!("cargo {}", tests[0]));
    // Both uses are bracketed by checks of the inputs.
    let checks = query(
        "SELECT detail FROM run_phase WHERE name = 'fingerprint-recheck' \
         AND detail LIKE '%test run' ORDER BY started_ms",
    )?;
    let checks = checks
        .iter()
        .filter_map(|row| row["detail"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        checks,
        [
            "before the practices test run",
            "after the practices test run",
            "before the test run",
            "after the test run"
        ]
    );
    Ok(())
}
