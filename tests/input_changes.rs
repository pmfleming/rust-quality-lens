//! A measurement whose inputs change fails, naming the changed files, a
//! change made before an expensive test or coverage run stops the run before
//! that child process starts, and `enforce` starts the test command once for
//! both tools that use it, between checks of the inputs.
#![cfg(unix)]
#[path = "support/fake.rs"]
pub mod fake;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Result;
use fake::{Faked, NO_TRIGGER};
use project::Project;
use std::path::Path;

/// A measurement of `tool` with Cargo and Git replaced ([`fake::faked`]).
fn measure(project: &Project, history: &Path, tool: &str, trigger: &str) -> Result<Faked> {
    faked(project, history, &["measure", tool], trigger)
}

/// `rqlens <args>` with Cargo and Git replaced.
fn faked(project: &Project, history: &Path, args: &[&str], trigger: &str) -> Result<Faked> {
    fake::faked(project, history, args, trigger, &[])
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
    fake::history(
        history,
        "SELECT path, change, checkpoint FROM run_input_change",
    )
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
            .any(|call| call.starts_with("llvm-cov") && call.contains("--json")),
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
    let query = |sql: &str| fake::history(&db, sql);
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

/// Each tool's artifact row: (tool, input digest).
fn artifact_digests(project: &Project) -> Result<std::collections::BTreeMap<String, String>> {
    Ok(project
        .query("SELECT tool, input_digest FROM artifact")?
        .into_iter()
        .filter_map(|row| {
            Some((
                row["tool"].as_str()?.to_string(),
                row["input_digest"].as_str()?.to_string(),
            ))
        })
        .collect())
}

#[test]
fn a_change_during_a_late_tool_keeps_the_tools_published_before_it() -> Result<()> {
    let project = Project::library("late-change", "pub fn value() -> u8 { 1 }\n")?;
    let history = tempfile::tempdir()?;
    let db = history.path().join("runs.db");
    faked(&project, &db, &["measure", "all"], NO_TRIGGER)?.succeeded()?;
    let before = artifact_digests(&project)?;

    project.write("src/lib.rs", "pub fn value() -> u8 { 2 }\n")?;
    // The correctness run comes late: coverage and every static tool
    // before it are published by then.
    let late = faked(&project, &db, &["measure", "all"], "test --workspace")?;
    assert_stopped(&late, "after the test run");
    let after = assert_published_before_the_test_run(&project, &late, &before)?;
    assert_eq!(
        recorded_changes(&db)?,
        [
            serde_json::json!({"path": "src/added.rs", "change": "added",
            "checkpoint": "after the test run"})
        ]
    );

    // Some tools new and some old is not a current measurement, whether
    // the tree keeps the late change or goes back to what the new tools saw.
    assert_stale_mix(&project, &db, false)?;
    std::fs::remove_file(project.join("src/added.rs"))?;
    assert_stale_mix(&project, &db, true)?;

    // The next run starts where the last one stopped.
    let rerun = faked(&project, &db, &["measure", "all"], NO_TRIGGER)?;
    let stdout = rerun.succeeded()?.stdout();
    assert!(
        stdout.contains("hotspots: complete, reused: measured"),
        "{stdout}"
    );
    assert_eq!(artifact_digests(&project)?["map"], after["hotspots"]);
    Ok(())
}

/// `check --fail-on partial` after a stopped run fails, with the tools the
/// run did not publish stale, and hotspots, which it did, stale unless the
/// tree is `reverted` to what the run measured.
fn assert_stale_mix(project: &Project, db: &Path, reverted: bool) -> Result<()> {
    // The same Cargo as the measurement: the toolchain is an input.
    let check = faked(project, db, &["check", "--fail-on", "partial"], NO_TRIGGER)?;
    assert!(!check.output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&check.output.stdout)?;
    let stale = report["stale_artifacts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for tool in ["correctness-run", "map"] {
        assert!(stale.contains(&tool.into()), "{tool}: {stale:?}");
    }
    assert_eq!(stale.contains(&"hotspots".into()), !reverted, "{stale:?}");
    assert!(
        report["failed_policies"].to_string().contains("partial"),
        "{}",
        report["failed_policies"]
    );
    Ok(())
}

/// The stopped run printed and published coverage and the static tools
/// before the test run, and left the test run and the tools after it as
/// they were (`before`). Returns the digests now.
fn assert_published_before_the_test_run(
    project: &Project,
    late: &Faked,
    before: &std::collections::BTreeMap<String, String>,
) -> Result<std::collections::BTreeMap<String, String>> {
    let stdout = late.stdout();
    assert!(stdout.contains("hotspots: ") && stdout.contains("coverage: "));
    assert!(!stdout.contains("correctness-run: ") && !stdout.contains("map: "));
    let after = artifact_digests(project)?;
    for tool in ["hotspots", "coverage", "function-risk"] {
        assert_ne!(after[tool], before[tool], "{tool} was published");
    }
    for tool in ["correctness-run", "test-quality", "map"] {
        assert_eq!(after[tool], before[tool], "{tool} was not");
    }
    Ok(after)
}
