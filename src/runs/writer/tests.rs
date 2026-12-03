use super::{Message, ProjectRef, Run, RunStore, SCHEMA, Staged, State, Status};
use anyhow::Result;
use std::path::Path;

fn staged(transaction: u64, tool: &str, root: &Path) -> Box<Staged> {
    Box::new(Staged {
        transaction,
        tool: tool.into(),
        project: ProjectRef {
            root: root.to_path_buf(),
            name: "fixture".into(),
            record: true,
        },
        store: "target/analysis".into(),
        complete: Some(false),
        input_digest: Some("input".into()),
        config_digest: Some("config".into()),
        rustc_version: None,
        source_digest: None,
        row_count: 3,
        rows_digest: "digest".into(),
        gaps: vec![("missing".into(), "coverage".into())],
        metrics: vec![("sloc".into(), 29.0)],
        modules: Vec::new(),
        coverage: vec![("src/lib.rs".into(), 80.0)],
        findings: Vec::new(),
        capabilities: Vec::new(),
        outcomes: Vec::new(),
        duration_ms: None,
    })
}

#[test]
fn only_committed_publications_record_project_state() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("project");
    std::fs::create_dir(&root)?;
    let mut state = State::new(RunStore::open(&directory.path().join("runs.db"), &SCHEMA)?.store);
    let settled = |transaction, published| Message::Settled {
        transaction,
        published,
    };
    state.handle(Message::Start(Box::new(Run {
        run_id: "r1".into(),
        command: "measure".into(),
        status: "running".into(),
        ..Run::default()
    })))?;
    state.handle(Message::Staged(staged(1, "hotspots", &root)))?;
    state.handle(Message::Timed {
        tool: "hotspots".into(),
        duration_ms: 5,
    })?;
    state.handle(Message::Staged(staged(2, "clones", &root)))?;
    state.handle(Message::Staged(staged(3, "map", &root)))?;
    state.handle(settled(1, true))?;
    state.handle(settled(2, false))?;
    // Transaction 3 never ends before the run does.
    state.handle(Message::Finish {
        ended_at: "2026-11-26T00:00:01Z".into(),
        duration_ms: 1000,
        status: Status::Succeeded,
        error: None,
    })?;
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
