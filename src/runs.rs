//! Run history: a per-machine record of every rqlens run, kept to review the
//! lens's own performance and the effectiveness of its recommendations.
//!
//! The record lives in `runs.db`, separate from the evidence in `lens.db`.
//! Nothing reads it to pass or fail a project. Recording never fails a
//! command: problems become warnings on stderr. See `docs/run-history.md`.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

mod abandoned;
mod capture;
mod cli;
mod lifecycle;
mod project;
mod recorder;
mod review;
mod schema;
mod store;
mod timing;
mod writer;

pub(crate) use cli::run as command;
pub(crate) use recorder::{
    command as record_command, committed, current_run_id, discarded, finish, inputs_changed,
    limit_results, phase, policy_outcome, project_loaded, published, start, summed_phase,
    tool_started, tool_timed,
};
pub(crate) use schema::RunLimit;
pub(crate) use writer::Status;

/// Run-history database path, or `off` to record nothing.
pub(crate) const RUNS_DB_ENV: &str = "RQLENS_RUNS_DB";
/// Set for child processes, naming the run that started them.
pub(crate) const PARENT_RUN_ENV: &str = "RQLENS_PARENT_RUN";

/// `[runs]`: whether this project's runs are recorded.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) record: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { record: true }
    }
}

pub(crate) fn config_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "record": {"type": "boolean", "default": true,
            "description": "Record this project's runs in the per-machine run history (never used by gates)."},
    }})
}

/// Where run history is kept, or `None` when recording is switched off.
pub(crate) fn database_path() -> Option<PathBuf> {
    match std::env::var_os(RUNS_DB_ENV) {
        Some(value) if value.is_empty() || value == "off" || value == "0" => None,
        Some(value) => Some(PathBuf::from(value)),
        None => default_directory().map(|directory| directory.join("rqlens").join("runs.db")),
    }
}

/// The per-user state directory: `$XDG_STATE_HOME`, else `~/.local/state`;
/// `%LOCALAPPDATA%` on Windows.
fn default_directory() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if cfg!(windows) {
        return absolute("LOCALAPPDATA");
    }
    absolute("XDG_STATE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
}
