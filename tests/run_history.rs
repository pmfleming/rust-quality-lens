//! Run history: every run is recorded per machine with its project and
//! outcome, recording never fails a command, and projects can opt out.
#[path = "support/project.rs"]
pub mod project;
use anyhow::{Context, Result};
use project::Project;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

const RUNS_DB: &str = "RQLENS_RUNS_DB";

/// `rqlens` recording its history at `db`.
fn rqlens(db: &Path) -> Command {
    let mut command = project::rqlens();
    command.env(RUNS_DB, db);
    command
}

/// `rqlens runs <args>` against the history at `db`.
fn runs(db: &Path, args: &[&str]) -> Result<Output> {
    Ok(rqlens(db).arg("runs").args(args).output()?)
}

fn history(db: &Path, sql: &str) -> Result<Vec<Value>> {
    let output = runs(db, &["query", sql])?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn recorded(project: &Project, db: &Path, args: &[&str]) -> Result<Output> {
    Ok(project.command(args).env(RUNS_DB, db).output()?)
}

fn record(project: &Project, db: &Path, args: &[&str]) -> Result<()> {
    let output = recorded(project, db, args)?;
    anyhow::ensure!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn runs_are_recorded_with_their_project_and_outcome() -> Result<()> {
    let project = Project::library("history-fixture", "pub fn value() -> u8 { 1 }\n")?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("state/runs.db");

    let measured = project
        .command(&["measure", "hotspots"])
        .env(RUNS_DB, &db)
        .env("RQLENS_PARENT_RUN", "parent-run")
        .output()?;
    assert!(measured.status.success());
    let failed = recorded(&project, &db, &["query", "SELECT no_such_column"])?;
    assert!(!failed.status.success(), "the failing query still fails");
    let queried = recorded(
        &project,
        &db,
        &["query", "SELECT COUNT(*) AS n FROM artifact"],
    )?;
    assert!(
        queried.status.success(),
        "a query that works is not recorded"
    );

    let rows = history(
        &db,
        "SELECT r.command, r.status, r.error, r.parent_run_id, r.project_id, r.ended_at, \
         r.duration_ms, p.name FROM run r JOIN project p USING (project_id) ORDER BY r.started_at",
    )?;
    // Without `project_name`, a project is named after its directory.
    let name = project
        .path()
        .file_name()
        .context("fixture directory name")?
        .to_string_lossy()
        .into_owned();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["command"], "measure");
    assert_eq!(rows[0]["status"], "succeeded");
    assert_eq!(rows[0]["parent_run_id"], "parent-run");
    assert_eq!(rows[0]["name"], name.as_str());
    assert!(rows[0]["ended_at"].is_string() && rows[0]["duration_ms"].is_i64());
    assert_eq!(rows[1]["status"], "failed");
    assert!(
        rows[1]["error"].as_str().is_some_and(
            |error| error.contains("no_such_column") && error.contains("`rqlens schema` lists")
        ),
        "{rows:?}"
    );
    assert_eq!(
        rows[0]["project_id"], rows[1]["project_id"],
        "one stable key"
    );

    let listed = runs(&db, &[])?;
    let listed = String::from_utf8(listed.stdout)?;
    assert!(listed.contains(&name) && listed.contains("measure hotspots"));
    let count = history(&db, "SELECT COUNT(*) AS runs FROM run")?;
    assert_eq!(count[0]["runs"], 2, "reading the history is not recorded");
    check_timing(&db)
}

#[test]
fn opted_out_projects_and_switched_off_history_record_nothing() -> Result<()> {
    let project = Project::library("private-fixture", "pub fn value() -> u8 { 1 }\n")?;
    project.config("[runs]\nrecord = false\n")?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    record(&project, &db, &["measure", "hotspots"])?;
    let count = history(&db, "SELECT COUNT(*) AS runs FROM run")?;
    assert_eq!(count[0]["runs"], 0);

    let off = project::expect(project::rqlens().args(["runs", "path"]), false)?;
    assert!(String::from_utf8_lossy(&off.stderr).contains("switched off"));
    Ok(())
}

/// Unset, the history is the user's state directory: `$XDG_STATE_HOME`
/// when it is absolute, else `~/.local/state`.
#[test]
fn the_history_defaults_to_the_user_state_directory() -> Result<()> {
    let home = tempfile::tempdir()?;
    let state = home.path().join("state");
    for (xdg, expected) in [
        (state.as_os_str(), state.join("rqlens/runs.db")),
        (
            "relative".as_ref(),
            home.path().join(".local/state/rqlens/runs.db"),
        ),
    ] {
        let mut command = project::rqlens();
        command
            .env_remove(RUNS_DB)
            .env("HOME", home.path())
            .env("XDG_STATE_HOME", xdg)
            .args(["runs", "path"]);
        let output = project::expect(&mut command, true)?;
        assert_eq!(
            String::from_utf8(output.stdout)?.trim(),
            expected.to_string_lossy()
        );
    }
    Ok(())
}

#[test]
fn an_unreadable_history_is_moved_aside_and_recording_continues() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    std::fs::write(&db, "not a database")?;
    let temporary = directory.path().join("tmp");
    std::fs::create_dir(&temporary)?;
    let output = project::expect(rqlens(&db).env("TMPDIR", &temporary).arg("schema"), true)?;
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("moved it to"), "{stderr}");
    let moved = std::fs::read_dir(temporary.join("rqlens-runs"))?
        .next()
        .context("a moved file")??;
    assert_eq!(std::fs::read_to_string(moved.path())?, "not a database");
    let rows = history(&db, "SELECT command, project_id FROM run")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["command"], "schema");
    assert!(rows[0]["project_id"].is_null(), "schema loads no project");
    Ok(())
}

#[test]
fn each_publication_records_project_state_and_policy_outcomes() -> Result<()> {
    let project = Project::library("state-fixture", "pub fn value() -> u8 { 1 }\n")?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    record(&project, &db, &["measure", "hotspots"])?;
    record(&project, &db, &["measure", "hotspots", "--no-reuse"])?;
    project.write(
        "src/lib.rs",
        "pub fn value(flag: bool) -> u8 {\n    if flag { 1 } else { 2 }\n}\n",
    )?;
    record(&project, &db, &["measure", "hotspots"])?;
    record(&project, &db, &["check"])?;

    let tools = history(
        &db,
        "SELECT t.published, t.complete, t.deterministic, t.rows_digest, t.source_digest, t.duration_ms, \
         m.value AS sloc \
         FROM run_tool t JOIN run_metric m ON m.run_id = t.run_id AND m.ordinal = t.ordinal \
         AND m.name = 'sloc' WHERE t.tool = 'hotspots' ORDER BY t.run_id",
    )?;
    assert_eq!(tools.len(), 3, "{tools:?}");
    for tool in &tools {
        assert_eq!(tool["published"], 1);
        assert_eq!(tool["deterministic"], 1);
        assert!(tool["duration_ms"].is_i64());
    }
    assert_eq!(
        tools[0]["rows_digest"], tools[1]["rows_digest"],
        "same inputs, same rows"
    );
    assert!(tools[0]["source_digest"].is_string());
    assert_eq!(
        tools[0]["source_digest"], tools[1]["source_digest"],
        "same code, same source digest"
    );
    assert_ne!(tools[1]["source_digest"], tools[2]["source_digest"]);
    assert_ne!(tools[1]["rows_digest"], tools[2]["rows_digest"]);
    assert!(tools[2]["sloc"].as_f64() > tools[1]["sloc"].as_f64());

    let modules = history(&db, "SELECT DISTINCT path FROM run_module")?;
    assert_eq!(modules, vec![serde_json::json!({"path": "src/lib.rs"})]);
    let policy = history(&db, "SELECT passed FROM run_policy")?;
    assert_eq!(policy, vec![serde_json::json!({"passed": 1})]);
    limits_are_recorded_per_class(&db)
}

/// Limit results are kept per limit and class; clones and locality were not
/// measured, so the limits that read them could not be judged.
fn limits_are_recorded_per_class(db: &Path) -> Result<()> {
    let limits = history(
        db,
        "SELECT class, status, COUNT(*) AS n FROM run_limit GROUP BY class, status ORDER BY class, status",
    )?;
    let counts = |class: &str| {
        let rows = limits.iter().filter(|row| row["class"] == class);
        rows.map(|row| (row["status"].clone(), row["n"].clone()))
            .collect::<Vec<_>>()
    };
    for class in ["external_tests", "inline_tests", "project"] {
        let judged = counts(class);
        assert_eq!(judged.len(), 2, "{class}: {limits:?}");
        assert_eq!(judged[0], ("incomplete".into(), 4.into()), "{class}");
        assert_eq!(judged[1], ("passed".into(), 7.into()), "{class}");
    }
    Ok(())
}

#[test]
fn reused_evidence_is_recorded_as_a_phase_not_a_publication() -> Result<()> {
    let project = Project::library("reuse-fixture", "pub fn value() -> u8 { 1 }\n")?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    for _ in 0..2 {
        record(&project, &db, &["measure", "hotspots"])?;
    }
    let tools = history(&db, "SELECT run_id FROM run_tool WHERE tool = 'hotspots'")?;
    assert_eq!(tools.len(), 1, "the second run published nothing");
    let reused = history(
        &db,
        "SELECT p.tool, p.detail, r.arguments FROM run_phase p JOIN run r USING (run_id) \
         WHERE p.name = 'evidence-reused'",
    )?;
    assert_eq!(reused.len(), 1, "{reused:?}");
    assert_eq!(reused[0]["tool"], "hotspots");
    let arguments = reused[0]["arguments"].as_str().unwrap_or_default();
    assert!(arguments.starts_with("measure hotspots"), "{arguments}");
    let detail = reused[0]["detail"].as_str().unwrap_or_default();
    assert!(detail.starts_with("measured "), "{detail}");
    Ok(())
}

#[test]
fn several_tools_are_measured_from_one_snapshot_in_one_run() -> Result<()> {
    let project = Project::library("several-fixture", "pub fn value() -> u8 { 1 }\n")?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    record(
        &project,
        &db,
        &["measure", "leverage", "hotspots", "leverage"],
    )?;
    let tools = history(
        &db,
        "SELECT t.tool, t.published FROM run_tool t ORDER BY t.ordinal",
    )?;
    assert_eq!(
        tools,
        vec![
            serde_json::json!({"tool": "hotspots", "published": 1}),
            serde_json::json!({"tool": "leverage", "published": 1}),
        ],
        "in the order of all, once each"
    );
    let snapshots = history(
        &db,
        "SELECT COUNT(*) AS n FROM run_phase WHERE name = 'fingerprint'",
    )?;
    assert_eq!(snapshots[0]["n"], 1);
    let subjects = history(&db, "SELECT subject FROM review_unaccounted")?;
    assert_eq!(
        subjects,
        vec![serde_json::json!({"subject": "leverage hotspots leverage"})]
    );
    Ok(())
}

#[test]
fn recommendations_are_followed_until_fixed_and_outcomes_kept() -> Result<()> {
    let project = Project::library(
        "lifecycle-fixture",
        "pub fn first(values: &[u8]) -> u8 {\n    *values.first().unwrap()\n}\n",
    )?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    project.commit_all("initial version")?;
    the_unwrap_is_flagged(&project, &db)?;
    fixing_it_is_a_recorded_defect(&project, &db)?;
    record(&project, &db, &["adoption"])?;
    let capabilities = history(&db, "SELECT COUNT(*) AS n FROM run_capability")?;
    assert!(capabilities[0]["n"].as_i64() > Some(0));
    // The defect commit touched a file the lens had flagged beforehand.
    let right = history(
        &db,
        "SELECT kind, outcome_files, flagged_files FROM review_outcomes",
    )?;
    assert_eq!(
        right,
        vec![serde_json::json!({"kind": "defect", "outcome_files": 1, "flagged_files": 1})]
    );
    let rules = history(
        &db,
        "SELECT fixed, open, days_to_fix FROM review_rules WHERE rule_id = 'rust.reliability.unwrap'",
    )?;
    assert_eq!(rules[0]["fixed"], 1, "{rules:?}");
    assert_eq!(rules[0]["open"], 0);
    check_report_and_pruning(&project, &db)
}

/// A two-package project whose packages each hold a production `unwrap`,
/// with one configuration per package over the same project root.
fn two_packages(runs: impl Fn(&str) -> String) -> Result<Project> {
    let project = Project::empty()?;
    project.write(
        "Cargo.toml",
        "[workspace]\nresolver='3'\nmembers=['a', 'b']\n",
    )?;
    for name in ["a", "b"] {
        let manifest = format!("[package]\nname='{name}'\nversion='0.0.0'\nedition='2024'\n");
        let source =
            format!("pub fn {name}(values: &[u8]) -> u8 {{\n    *values.first().unwrap()\n}}\n");
        let config = format!(
            "source_roots = ['{name}/src']\noutput_dir = 'target/{name}'\n{}\
             [rust]\nidentity_resolution = 'disabled'\n",
            runs(name)
        );
        project
            .write(&format!("{name}/Cargo.toml"), &manifest)?
            .write(&format!("{name}/src/lib.rs"), &source)?
            .write(&format!("{name}.toml"), &config)?;
    }
    project.commit_all("two packages")?;
    Ok(project)
}

/// Measures package `name` of [`two_packages`] with its own configuration.
fn measure_package(project: &Project, db: &Path, name: &str) -> Result<()> {
    let mut command = rqlens(db);
    command
        .args(["measure", "reliability", "--config"])
        .arg(project.join(&format!("{name}.toml")))
        .current_dir(project.path());
    project::expect(&mut command, true)?;
    Ok(())
}

/// Where each package's `unwrap` stands, as `path status resolution`.
fn unwraps(db: &Path) -> Result<Vec<String>> {
    let rows = history(
        db,
        "SELECT path || ' ' || status || ' ' || COALESCE(resolution, '-') AS state FROM finding \
         WHERE rule_id = 'rust.reliability.unwrap' ORDER BY path",
    )?;
    let states = rows.iter().filter_map(|row| row["state"].as_str());
    Ok(states.map(str::to_string).collect())
}

/// Without a panel, runs over one project root share a history, so a run of
/// one part resolves the findings of the other.
#[test]
fn runs_of_different_parts_without_a_panel_resolve_each_other() -> Result<()> {
    let project = two_packages(|_| String::new())?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    measure_package(&project, &db, "a")?;
    measure_package(&project, &db, "b")?;
    assert_eq!(
        unwraps(&db)?,
        [
            "a/src/lib.rs resolved config-changed",
            "b/src/lib.rs open -"
        ]
    );
    Ok(())
}

/// Each panel keeps its own history over one project root: a run resolves
/// only its own panel's findings, and results are read per panel.
#[test]
fn a_panel_resolves_only_its_own_findings() -> Result<()> {
    let project = two_packages(|name| format!("[runs]\npanel = '{name}'\n"))?;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("runs.db");
    measure_package(&project, &db, "a")?;
    measure_package(&project, &db, "b")?;
    assert_eq!(
        unwraps(&db)?,
        ["a/src/lib.rs open -", "b/src/lib.rs open -"],
        "b did not measure a"
    );

    project.write("a/src/lib.rs", "pub fn a() -> u8 {\n    1\n}\n")?;
    measure_package(&project, &db, "b")?;
    assert_eq!(unwraps(&db)?[0], "a/src/lib.rs open -", "only a can tell");
    measure_package(&project, &db, "a")?;
    assert_eq!(
        unwraps(&db)?,
        ["a/src/lib.rs resolved fixed", "b/src/lib.rs open -"]
    );
    panels_are_read_separately(&project, &db)
}

/// SQL joins `project.panel`; `runs` and `runs report` take `--panel`.
fn panels_are_read_separately(project: &Project, db: &Path) -> Result<()> {
    let open = history(
        db,
        "SELECT p.panel, COUNT(*) AS n FROM finding f JOIN project p USING (project_id) \
         WHERE f.rule_id = 'rust.reliability.unwrap' AND f.status = 'open' GROUP BY p.panel",
    )?;
    assert_eq!(open, vec![serde_json::json!({"panel": "b", "n": 1})]);

    let listed = |panel: &[&str]| -> Result<String> {
        let mut command = rqlens(db);
        command.args(["runs", "list", "--project"]);
        command.arg(project.path()).args(panel);
        Ok(String::from_utf8(
            project::expect(&mut command, true)?.stdout,
        )?)
    };
    let a = listed(&["--panel", "a"])?;
    assert!(a.contains(" [a]") && !a.contains(" [b]"), "{a}");
    assert_eq!(a.lines().count(), 2, "{a}");
    assert!(
        listed(&[])?.contains("No matching runs"),
        "no run was without a panel"
    );
    let alone = runs(db, &["report", "--panel", "a"])?;
    assert!(!alone.status.success(), "--panel needs --project");
    Ok(())
}

#[test]
fn a_blank_panel_is_rejected() -> Result<()> {
    let project = Project::library("blank-panel", "pub fn value() -> u8 { 1 }\n")?;
    for panel in ["", " ", " a"] {
        project.config(&format!("[runs]\npanel = '{panel}'\n"))?;
        let output = project.expect(&["measure", "hotspots"], false)?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(stderr.contains("runs.panel"), "{panel:?}: {stderr}");
    }
    Ok(())
}

/// The first reliability run opens a production finding that policy counts.
fn the_unwrap_is_flagged(project: &Project, db: &Path) -> Result<()> {
    record(project, db, &["measure", "reliability"])?;
    let open = history(
        db,
        "SELECT rule_id, path, status, scope, policy_selected FROM finding WHERE tool = 'reliability'",
    )?;
    assert!(
        open.iter().any(|row| row["path"] == "src/lib.rs"
            && row["status"] == "open"
            && row["scope"] == "production"
            && row["policy_selected"] == 1),
        "{open:?}"
    );
    let rules = history(
        db,
        "SELECT open, open_in_policy FROM review_rules WHERE rule_id = 'rust.reliability.unwrap'",
    )?;
    assert_eq!(rules[0]["open_in_policy"], rules[0]["open"], "{rules:?}");
    Ok(())
}

/// A "fix crash" commit is a defect outcome, and the next run resolves the
/// finding as fixed.
fn fixing_it_is_a_recorded_defect(project: &Project, db: &Path) -> Result<()> {
    // Commit times have whole seconds; the fix must land after the first run.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    project.write(
        "src/lib.rs",
        "pub fn first(values: &[u8]) -> Option<u8> {\n    values.first().copied()\n}\n",
    )?;
    project.git(&["commit", "-q", "-am", "fix crash in first"])?;
    record(project, db, &["outcomes"])?;
    let outcomes = history(
        db,
        "SELECT o.kind, f.path FROM outcome o JOIN outcome_file f USING (project_id, commit_hash, kind)",
    )?;
    assert_eq!(
        outcomes,
        vec![serde_json::json!({"kind": "defect", "path": "src/lib.rs"})]
    );
    record(project, db, &["measure", "reliability"])?;
    let resolved = history(
        db,
        "SELECT f.status, f.resolution, e.kind FROM finding f JOIN finding_event e \
         USING (project_id, finding_id) WHERE f.path = 'src/lib.rs' AND e.kind = 'resolved'",
    )?;
    assert!(!resolved.is_empty(), "the fix is recorded");
    for row in &resolved {
        assert_eq!(row["status"], "resolved");
        assert_eq!(row["resolution"], "fixed", "{resolved:?}");
    }
    Ok(())
}

fn check_report_and_pruning(project: &Project, db: &Path) -> Result<()> {
    let report = runs(db, &["report", "--project"])?;
    assert!(!report.status.success(), "--project needs a directory");
    let mut command = rqlens(db);
    command
        .args(["runs", "report", "--project"])
        .arg(project.path());
    let report = project::expect(&mut command, true)?;
    let report = String::from_utf8(report.stdout)?;
    for section in [
        "# Lens performance",
        "Time no step accounts for",
        "Recommendations by rule",
        "Was the lens right?",
    ] {
        assert!(report.contains(section), "{report}");
    }
    assert!(report.contains("rust.reliability.unwrap"));
    let unaccounted = history(
        db,
        "SELECT runs, unaccounted_percent FROM review_unaccounted \
         WHERE command = 'measure' AND subject = 'reliability'",
    )?;
    assert!(
        unaccounted[0]["runs"].as_i64().is_some_and(|runs| runs > 0),
        "{unaccounted:?}"
    );

    let pruned = runs(db, &["prune", "--older-than-days", "0"])?;
    assert!(pruned.status.success());
    let left = history(
        db,
        "SELECT (SELECT COUNT(*) FROM run_phase) AS phases, (SELECT COUNT(*) FROM finding) AS findings",
    )?;
    assert_eq!(left[0]["phases"], 0);
    assert!(
        left[0]["findings"].as_i64() > Some(0),
        "findings outlive pruning"
    );
    Ok(())
}

fn check_timing(db: &Path) -> Result<()> {
    let phases = history(db, "SELECT DISTINCT name FROM run_phase ORDER BY name")?;
    let phases = phases
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect::<Vec<_>>();
    for expected in [
        "config",
        "evidence-commit",
        "facts-annotate",
        "fingerprint",
        "fingerprint-recheck",
        "helper-decode",
        "helper-stamp",
        "history-write",
        "publish",
        "source-facts",
    ] {
        assert!(phases.contains(&expected), "{phases:?}");
    }
    let published = history(
        db,
        "SELECT p.detail, p.tool, p.started_ms, r.duration_ms, r.unaccounted_ms \
         FROM run_phase p JOIN run r USING (run_id) WHERE p.name = 'publish'",
    )?;
    let number = |name: &str| published[0][name].as_i64().unwrap_or(-1);
    let duration = number("duration_ms");
    assert!(
        (0..=duration).contains(&number("started_ms")),
        "{published:?}"
    );
    assert!(
        (0..duration).contains(&number("unaccounted_ms")),
        "{published:?}"
    );
    assert_eq!(published[0]["tool"], "hotspots");
    assert!(
        published[0]["detail"]
            .as_str()
            .is_some_and(|detail| detail.ends_with(" rows")),
        "{published:?}"
    );
    let commands = history(
        db,
        "SELECT program, status, duration_ms, started_ms FROM run_command \
         WHERE arguments LIKE 'metadata%'",
    )?;
    assert!(!commands.is_empty());
    assert!(commands[0]["started_ms"].is_i64(), "{commands:?}");
    assert_eq!(commands[0]["program"], "cargo");
    assert_eq!(commands[0]["status"], "passed");
    assert!(
        commands[0]["duration_ms"]
            .as_i64()
            .is_some_and(|ms| ms >= 0)
    );
    Ok(())
}
