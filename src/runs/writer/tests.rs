use super::{Message, ProjectRef, Run, RunStore, SCHEMA, Staged, State, Status, Step};
use crate::runs::schema::{RunCommand, RunInputChange, RunPhase, RunTool};
use anyhow::Result;
use std::path::Path;
use std::time::Instant;

fn staged(transaction: u64, tool: &str, root: &Path) -> Box<Staged> {
    Box::new(Staged {
        transaction,
        project: ProjectRef {
            root: root.to_path_buf(),
            name: "fixture".into(),
            panel: None,
            record: true,
        },
        row: RunTool {
            tool: tool.into(),
            store: "target/analysis".into(),
            complete: Some(false),
            row_count: 3,
            rows_digest: "digest".into(),
            input_digest: Some("input".into()),
            config_digest: Some("config".into()),
            ..RunTool::default()
        },
        gaps: vec![("missing".into(), "coverage".into())],
        metrics: vec![("sloc".into(), 29.0)],
        modules: Vec::new(),
        coverage: vec![("src/lib.rs".into(), 80.0)],
        findings: Vec::new(),
        capabilities: Vec::new(),
        outcomes: Vec::new(),
    })
}

#[test]
fn only_committed_publications_record_project_state() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("project");
    std::fs::create_dir(&root)?;
    let mut state = started(directory.path(), "measure")?;
    let settled = |transaction, published| Message::Settled {
        transaction,
        published,
    };
    state.handle(Message::Staged(staged(1, "hotspots", &root)))?;
    state.handle(Message::Timed {
        tool: "hotspots".into(),
        duration_ms: 5,
        ended_ms: None,
    })?;
    state.handle(Message::Staged(staged(2, "clones", &root)))?;
    state.handle(Message::Staged(staged(3, "map", &root)))?;
    state.handle(settled(1, true))?;
    state.handle(settled(2, false))?;
    // Transaction 3 never ends before the run does.
    finish(&mut state, 1000)?;
    let tools = state.store.query_json(
        "SELECT tool, published, duration_ms, \
         (SELECT COUNT(*) FROM run_gap g WHERE g.run_id = t.run_id AND g.ordinal = t.ordinal) AS gaps, \
         (SELECT COUNT(*) FROM run_metric m WHERE m.run_id = t.run_id AND m.ordinal = t.ordinal) AS metrics \
         FROM run_tool t ORDER BY ordinal",
    )?;
    let summary = tools
        .iter()
        .map(|row| {
            (
                row["tool"].as_str().unwrap_or_default().to_string(),
                row["published"].as_i64(),
                row["duration_ms"].as_i64(),
                row["gaps"].as_i64(),
                row["metrics"].as_i64(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        vec![
            ("hotspots".to_string(), Some(1), Some(5), Some(1), Some(1)),
            ("clones".to_string(), Some(0), None, Some(1), Some(0)),
            ("map".to_string(), Some(0), None, Some(1), Some(0)),
        ]
    );
    let modules = state
        .store
        .query_json("SELECT path, line_coverage_percent FROM run_module")?;
    assert_eq!(modules.len(), 1, "discarded state is not kept");
    assert_eq!(modules[0]["line_coverage_percent"], 80.0);
    Ok(())
}

/// A recorder state with run `r1` of `command` started.
fn started(directory: &Path, command: &str) -> Result<State> {
    let mut state = State::new(RunStore::open(&directory.join("runs.db"), &SCHEMA)?.store);
    state.handle(Message::Start(Box::new(Run {
        run_id: "r1".into(),
        command: command.into(),
        status: "running".into(),
        ..Run::default()
    })))?;
    Ok(state)
}

fn finish(state: &mut State, duration_ms: i64) -> Result<()> {
    state.handle(Message::Finish {
        ended_at: "2026-11-26T00:00:01Z".into(),
        duration_ms,
        finishing: Instant::now(),
        status: Status::Succeeded,
        error: None,
    })
}

#[test]
fn time_no_step_covers_is_recorded_as_unaccounted() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut state = started(directory.path(), "measure")?;
    // A command inside a phase, then a tool.
    let command = RunCommand {
        duration_ms: 100,
        started_ms: Some(50),
        ..RunCommand::default()
    };
    state.handle(Message::Step(Step::Command(command, Vec::new())))?;
    let phase = RunPhase {
        name: "config".into(),
        duration_ms: 200,
        started_ms: Some(0),
        ..RunPhase::default()
    };
    state.handle(Message::Step(Step::Phase(phase)))?;
    state.handle(Message::Timed {
        tool: "hotspots".into(),
        duration_ms: 300,
        ended_ms: Some(600),
    })?;
    finish(&mut state, 1000)?;
    let run = state.store.query_json("SELECT unaccounted_ms FROM run")?;
    assert_eq!(run[0]["unaccounted_ms"], 1000 - 200 - 300);
    Ok(())
}

#[test]
fn summed_steps_and_the_history_wait_are_phases() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut state = started(directory.path(), "check")?;
    for started_ms in [700, 750] {
        state.handle(Message::Summed {
            name: "evidence-read",
            started_ms: Some(started_ms),
            duration_ms: 10,
        })?;
    }
    finish(&mut state, 1000)?;
    let run = state.store.query_json("SELECT unaccounted_ms FROM run")?;
    assert_eq!(run[0]["unaccounted_ms"], 1000 - 20);
    let phases = state.store.query_json(
        "SELECT name, detail, duration_ms, started_ms FROM run_phase ORDER BY ordinal",
    )?;
    assert_eq!(phases[0]["name"], "evidence-read");
    assert_eq!(phases[0]["detail"], "2 steps");
    assert_eq!(phases[0]["duration_ms"], 20);
    assert!(phases[0]["started_ms"].is_null());
    assert_eq!(phases[1]["name"], "history-write");
    assert_eq!(phases[1]["started_ms"], 1000, "after the run's duration");
    Ok(())
}

#[test]
fn input_changes_are_kept_with_their_run() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut state = started(directory.path(), "measure")?;
    state.handle(Message::InputsChanged(vec![RunInputChange {
        path: "src/generated.rs".into(),
        change: "added".into(),
        checkpoint: "after coverage".into(),
        ..RunInputChange::default()
    }]))?;
    let rows = state
        .store
        .query_json("SELECT project, path, change, runs, checkpoint FROM review_input_changes")?;
    assert_eq!(
        rows,
        [
            serde_json::json!({"project": null, "path": "src/generated.rs", "change": "added",
            "runs": 1, "checkpoint": "after coverage"})
        ]
    );
    Ok(())
}

/// The test binaries a command ran are written with the command's ordinal.
#[test]
fn test_binaries_are_written_with_their_command() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut state = started(directory.path(), "measure")?;
    let binary = crate::runs::test_binaries::RunTestBinary {
        position: 1,
        build: "plain".into(),
        target: "tab_tests".into(),
        kind: "tests".into(),
        result: "ok".into(),
        duration_ms: 156_810,
        ..Default::default()
    };
    let command = RunCommand {
        program: "cargo".into(),
        duration_ms: 160_000,
        ..RunCommand::default()
    };
    state.handle(Message::Step(Step::Command(command, vec![binary])))?;
    finish(&mut state, 200_000)?;
    let rows = state.store.query_json(
        "SELECT c.program, b.target, b.duration_ms FROM run_test_binary b \
         JOIN run_command c ON c.run_id = b.run_id AND c.ordinal = b.command_ordinal",
    )?;
    assert_eq!(
        rows,
        [serde_json::json!({"program": "cargo", "target": "tab_tests", "duration_ms": 156_810})]
    );
    Ok(())
}
