//! Runs whose process ended without recording how: killed, or the machine
//! stopped. They stay `running` until a later run on the same host finds
//! their process gone and marks them `abandoned`.
use anyhow::Result;
use turso::Value;

use super::store::RunStore;

/// Marks this host's `running` runs whose process no longer exists as
/// `abandoned`, except `own`. A reused process id keeps a dead run
/// `running`, never the reverse. Where processes cannot be checked
/// (outside Unix) nothing changes.
pub(super) fn mark(store: &RunStore, own: Option<&str>) -> Result<()> {
    let host = hostname::get()
        .ok()
        .map(|host| host.to_string_lossy().into_owned());
    let rows = store.values(
        "SELECT run_id, pid FROM run WHERE status = 'running' AND host IS ?1",
        vec![host.map_or(Value::Null, Value::Text)],
    )?;
    for row in rows {
        let [Value::Text(run_id), Value::Integer(pid)] = row.as_slice() else {
            continue;
        };
        if Some(run_id.as_str()) != own && process_gone(*pid) {
            store.execute(
                "UPDATE run SET status = 'abandoned' WHERE run_id = ?1 AND status = 'running'",
                vec![Value::Text(run_id.clone())],
            )?;
        }
    }
    Ok(())
}

/// Whether no process with id `pid` exists.
#[cfg(unix)]
fn process_gone(pid: i64) -> bool {
    use rustix::{io::Errno, process};
    i32::try_from(pid)
        .ok()
        .and_then(process::Pid::from_raw)
        .is_some_and(|pid| process::test_kill_process(pid) == Err(Errno::SRCH))
}

#[cfg(not(unix))]
fn process_gone(_pid: i64) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::{RunStore, mark};
    use crate::runs::schema::{Run, SCHEMA};
    use anyhow::Result;

    #[test]
    fn runs_of_ended_processes_are_abandoned_and_live_ones_kept() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = RunStore::open(&directory.path().join("runs.db"), &SCHEMA)?.store;
        let mut ended = std::process::Command::new("true").spawn()?;
        let ended_pid = i64::from(ended.id());
        ended.wait()?;
        let host = hostname::get()
            .ok()
            .map(|host| host.to_string_lossy().into_owned());
        let alive = i64::from(std::process::id());
        let run = |run_id: &str, status: &str, host: Option<String>, pid: i64| Run {
            run_id: run_id.into(),
            status: status.into(),
            host,
            pid,
            ..Run::default()
        };
        store.upsert(
            &[
                run("killed", "running", host.clone(), ended_pid),
                run("live", "running", host.clone(), alive),
                run("own", "running", host.clone(), ended_pid),
                run(
                    "elsewhere",
                    "running",
                    Some("another-host".into()),
                    ended_pid,
                ),
                run("done", "failed", host, ended_pid),
            ],
            &[],
        )?;
        mark(&store, Some("own"))?;
        let statuses = store
            .query_json("SELECT run_id || ':' || status AS s FROM run ORDER BY run_id")?
            .iter()
            .filter_map(|row| row["s"].as_str().map(str::to_string))
            .collect::<Vec<_>>();
        assert_eq!(
            statuses,
            [
                "done:failed",
                "elsewhere:running",
                "killed:abandoned",
                "live:running",
                "own:running"
            ]
        );
        Ok(())
    }
}
