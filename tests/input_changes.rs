//! A measurement whose inputs change fails, naming the changed files, and a
//! change made before an expensive test or coverage run stops the run before
//! that child process starts.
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

fn real_cargo() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").context("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join("cargo"))
        .find(|cargo| cargo.is_file())
        .context("cargo on PATH")
}

/// A measurement of `tool` with Cargo replaced; returns its output and the
/// Cargo calls it made.
struct Faked {
    output: Output,
    calls: Vec<String>,
}

fn measure(project: &Project, history: &Path, tool: &str, trigger: &str) -> Result<Faked> {
    let bin = tempfile::tempdir()?;
    let cargo = bin.path().join("cargo");
    std::fs::write(&cargo, FAKE_CARGO)?;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))?;
    let log = bin.path().join("calls.log");
    let path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))?;
    let output = project
        .command(&["measure", tool])
        .env("PATH", path)
        .env("REAL_CARGO", real_cargo()?)
        .env("FAKE_LOG", &log)
        .env("FAKE_TRIGGER", trigger)
        .env("FAKE_WRITE", project.join("src/added.rs"))
        .env("RQLENS_RUNS_DB", history)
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
    // correctness run follows source fact extraction, which builds the
    // helper.
    for (tool, trigger, checkpoint) in [
        ("practices", "fmt", "before the practices test run"),
        ("correctness-run", "build", "before the test run"),
    ] {
        let project = Project::library("before-tests", "pub fn value() -> u8 { 1 }\n")?;
        let history = tempfile::tempdir()?;
        let faked = measure(&project, &history.path().join("runs.db"), tool, trigger)?;
        assert_stopped(&faked, checkpoint);
        assert!(
            faked.calls.iter().any(|call| call.starts_with(trigger)),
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
