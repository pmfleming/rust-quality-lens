//! `rqlens runs`: read the run history.
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;
use turso::Value;

use super::schema::SCHEMA;
use super::store::RunStore;
use crate::cli::RunsAction;

/// How long reading waits for the database to open before explaining why not.
const OPEN_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn run(action: Option<RunsAction>) -> Result<()> {
    let action = action.unwrap_or(RunsAction::List {
        limit: 20,
        project: None,
        panel: None,
    });
    let path = super::database_path()
        .with_context(|| format!("run history is switched off ({}=off)", super::RUNS_DB_ENV))?;
    if let RunsAction::Path = action {
        println!("{}", path.display());
        return Ok(());
    }
    if !path.exists() {
        println!(
            "No runs recorded yet; they will be kept in {}",
            path.display()
        );
        return Ok(());
    }
    let store = open(&path)?;
    match action {
        RunsAction::List {
            limit,
            project,
            panel,
        } => {
            mark_abandoned(&store);
            list(&store, limit, project_id(project, panel))
        }
        RunsAction::Query { sql } => {
            let rows = store.query_json(&sql).map_err(|error| {
                crate::store::hint_unknown_names(
                    error,
                    "`SELECT name, columns FROM schema_object` lists the run-history tables and their columns",
                )
            })?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::Value::Array(rows))?
            );
            Ok(())
        }
        RunsAction::Report { project, panel } => {
            mark_abandoned(&store);
            super::review::report(&store, project_id(project, panel).as_deref())
        }
        RunsAction::Prune { older_than_days } => {
            for (table, removed) in super::review::prune(&store, older_than_days)? {
                println!("{table}: removed {removed} rows");
            }
            Ok(())
        }
        RunsAction::Path => Ok(()),
    }
}

/// The key of the project at a directory, or of its part `panel`.
fn project_id(project: Option<PathBuf>, panel: Option<String>) -> Option<String> {
    let directory = project?;
    Some(super::project::identify(&directory, panel.as_deref()).project_id)
}

/// Marks runs whose process is gone as `abandoned` before showing them.
/// Reading goes on if that fails.
fn mark_abandoned(store: &RunStore) {
    if let Err(error) = super::abandoned::mark(store, None) {
        eprintln!("rqlens: could not mark abandoned runs: {error:#}");
    }
}

/// Opens the store on a helper thread, so a file held by a read-only
/// TursoBench session produces an explanation instead of a hang.
fn open(path: &Path) -> Result<RunStore> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let owned = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = sender.send(RunStore::open(&owned, &SCHEMA));
    });
    match receiver.recv_timeout(OPEN_WAIT) {
        Ok(opened) => {
            let opened = opened?;
            opened.report_moved(path);
            Ok(opened.store)
        }
        Err(_) => bail!(
            "{} did not open within {}s; a read-only TursoBench session blocks other \
             programs, so open it read-write",
            path.display(),
            OPEN_WAIT.as_secs()
        ),
    }
}

fn list(store: &RunStore, limit: u32, project: Option<String>) -> Result<()> {
    let mut parameters = vec![Value::Integer(i64::from(limit))];
    let filter = match project {
        Some(project) => {
            parameters.push(Value::Text(project));
            "WHERE r.project_id = ?2"
        }
        None => "",
    };
    let rows = store.values(
        &format!(
            "SELECT r.started_at, r.duration_ms, r.status, \
             COALESCE(p.name || ' [' || p.panel || ']', p.name, '-'), r.command, \
             r.arguments FROM run r LEFT JOIN project p ON p.project_id = r.project_id \
             {filter} ORDER BY r.started_at DESC LIMIT ?1"
        ),
        parameters,
    )?;
    if rows.is_empty() {
        println!("No matching runs.");
    }
    for row in rows {
        let text = |index: usize| match row.get(index) {
            Some(Value::Text(text)) => text.clone(),
            _ => String::new(),
        };
        let duration = match row.get(1) {
            Some(Value::Integer(ms)) => format_duration(*ms),
            _ => "-".into(),
        };
        let started = text(0).replace('T', " ");
        let started = started.get(..19).unwrap_or(&started);
        println!(
            "{started}  {duration:>7}  {:<9}  {:<24}  {} {}",
            text(2),
            text(3),
            text(4),
            text(5).split_once(' ').map_or("", |(_, rest)| rest)
        );
    }
    Ok(())
}

fn format_duration(milliseconds: i64) -> String {
    match milliseconds {
        ms if ms < 1000 => format!("{ms}ms"),
        ms if ms < 60_000 => format!("{:.1}s", ms as f64 / 1000.0),
        ms => format!("{}m{:02}s", ms / 60_000, (ms % 60_000) / 1000),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn durations_read_at_a_glance() {
        assert_eq!(super::format_duration(820), "820ms");
        assert_eq!(super::format_duration(12_345), "12.3s");
        assert_eq!(super::format_duration(245_000), "4m05s");
    }
}
