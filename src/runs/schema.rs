//! Every run-history table, declared once. New columns go at the end of a
//! struct and must be `Option`, so existing databases extend in place.
use serde::{Deserialize, Serialize};

use super::store::{Derived, Parent, Record, RecordSpec, Schema};

/// One measured project, keyed so it survives moving or re-cloning the
/// checkout: the repository's root commit plus the project's directory inside
/// it, or the canonical path outside Git.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Project {
    pub(crate) project_id: String,
    pub(crate) name: String,
    pub(crate) root_commit: Option<String>,
    /// Project root relative to the repository top level; `.` at the top.
    pub(crate) relative_root: Option<String>,
    /// Absolute project root where it was last measured.
    pub(crate) path: String,
    pub(crate) first_seen: String,
    pub(crate) last_seen: String,
}

impl Record for Project {
    const NAME: &'static str = "project";
    const KEY: &'static [&'static str] = &["project_id"];
}

/// One rqlens invocation. `status` is `running` until the command ends, then
/// `succeeded`, `failed` or `panicked`; a run that stays `running` was killed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Run {
    /// Start time and process, so ids sort by start time.
    pub(crate) run_id: String,
    /// The rqlens run that started this process, if any. Not a declared
    /// foreign key: the parent's own record may have failed.
    pub(crate) parent_run_id: Option<String>,
    pub(crate) project_id: Option<String>,
    pub(crate) command: String,
    pub(crate) arguments: String,
    pub(crate) working_directory: String,
    pub(crate) started_at: String,
    pub(crate) ended_at: Option<String>,
    pub(crate) duration_ms: Option<i64>,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    pub(crate) rqlens_version: String,
    /// Identifies the executable: two builds of one version differ.
    pub(crate) rqlens_build: String,
    pub(crate) os: String,
    pub(crate) arch: String,
    pub(crate) host: Option<String>,
    pub(crate) pid: i64,
    pub(crate) project_root: Option<String>,
    /// The project's `HEAD` commit when the run started.
    pub(crate) revision: Option<String>,
    /// Whether tracked files had uncommitted changes.
    pub(crate) dirty: Option<bool>,
}

impl Record for Run {
    const NAME: &'static str = "run";
    const KEY: &'static [&'static str] = &["run_id"];
    const PARENTS: &'static [Parent] = &[Parent {
        columns: &["project_id"],
        table: "project",
        references: &["project_id"],
    }];
}

/// The complete run-history schema of this binary.
pub(crate) const SCHEMA: Schema = Schema {
    tables: &[RecordSpec::of::<Project>(), RecordSpec::of::<Run>()],
    derived: &[Derived {
        kind: "index",
        name: "run_project",
        sql: "CREATE INDEX run_project ON run(project_id, started_at)",
    }],
};
