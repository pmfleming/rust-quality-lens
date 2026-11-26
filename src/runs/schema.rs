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
    const PARENTS: &'static [Parent] = &[PROJECT];
}

const PROJECT: Parent = Parent {
    columns: &["project_id"],
    table: "project",
    references: &["project_id"],
};
const RUN: Parent = Parent {
    columns: &["run_id"],
    table: "run",
    references: &["run_id"],
};
const RUN_TOOL: Parent = Parent {
    columns: &["run_id", "ordinal"],
    table: "run_tool",
    references: &["run_id", "ordinal"],
};

/// One tool's publication within a run. `published` is false when the
/// evidence transaction rolled back, so the rows never reached `lens.db`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunTool {
    pub(crate) run_id: String,
    /// Publication order within the run.
    pub(crate) ordinal: i64,
    pub(crate) tool: String,
    pub(crate) project_id: Option<String>,
    /// The evidence directory the rows were published to.
    pub(crate) store: String,
    pub(crate) published: bool,
    pub(crate) complete: Option<bool>,
    /// Static re-analysis: unchanged inputs must give identical rows.
    pub(crate) deterministic: bool,
    /// Producing and publishing, for tools `measure` runs.
    pub(crate) duration_ms: Option<i64>,
    pub(crate) row_count: i64,
    /// Digest of every published row in order, without wall-clock columns.
    pub(crate) rows_digest: String,
    pub(crate) input_digest: Option<String>,
    pub(crate) config_digest: Option<String>,
    pub(crate) rustc_version: Option<String>,
}

impl Record for RunTool {
    const NAME: &'static str = "run_tool";
    const KEY: &'static [&'static str] = &["run_id", "ordinal"];
    const PARENTS: &'static [Parent] = &[RUN, PROJECT];
}

/// Why a publication was partial: `missing`, `stale` or `unsupported`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunGap {
    pub(crate) run_id: String,
    pub(crate) ordinal: i64,
    pub(crate) gap: i64,
    pub(crate) kind: String,
    pub(crate) detail: String,
}

impl Record for RunGap {
    const NAME: &'static str = "run_gap";
    const KEY: &'static [&'static str] = &["run_id", "ordinal", "gap"];
    const PARENTS: &'static [Parent] = &[RUN_TOOL];
}

/// A project-level measurement from one publication, such as total SLOC,
/// line coverage or findings of one severity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunMetric {
    pub(crate) run_id: String,
    pub(crate) ordinal: i64,
    pub(crate) name: String,
    pub(crate) value: f64,
}

impl Record for RunMetric {
    const NAME: &'static str = "run_metric";
    const KEY: &'static [&'static str] = &["run_id", "ordinal", "name"];
    const PARENTS: &'static [Parent] = &[RUN_TOOL];
}

/// One source file's state in a run: hotspot measurements and line coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunModule {
    pub(crate) run_id: String,
    pub(crate) project_id: String,
    pub(crate) path: String,
    pub(crate) module_key: Option<String>,
    pub(crate) sloc: Option<i64>,
    pub(crate) functions: Option<i64>,
    pub(crate) cyclomatic_max: Option<i64>,
    pub(crate) cognitive_max: Option<i64>,
    pub(crate) score: Option<f64>,
    pub(crate) risk_level: Option<String>,
    pub(crate) line_coverage_percent: Option<f64>,
}

impl Record for RunModule {
    const NAME: &'static str = "run_module";
    const KEY: &'static [&'static str] = &["run_id", "project_id", "path"];
    const PARENTS: &'static [Parent] = &[RUN, PROJECT];
}

/// The outcome of `check` or `enforce` in a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunPolicy {
    pub(crate) run_id: String,
    pub(crate) project_id: String,
    pub(crate) passed: bool,
    pub(crate) enabled_policies: String,
    pub(crate) failed_policies: String,
    pub(crate) exceeded_rules: i64,
}

impl Record for RunPolicy {
    const NAME: &'static str = "run_policy";
    const KEY: &'static [&'static str] = &["run_id", "project_id"];
    const PARENTS: &'static [Parent] = &[RUN, PROJECT];
}

/// The complete run-history schema of this binary.
pub(crate) const SCHEMA: Schema = Schema {
    tables: &[
        RecordSpec::of::<Project>(),
        RecordSpec::of::<Run>(),
        RecordSpec::of::<RunTool>(),
        RecordSpec::of::<RunGap>(),
        RecordSpec::of::<RunMetric>(),
        RecordSpec::of::<RunModule>(),
        RecordSpec::of::<RunPolicy>(),
    ],
    derived: &[
        Derived {
            kind: "index",
            name: "run_project",
            sql: "CREATE INDEX run_project ON run(project_id, started_at)",
        },
        Derived {
            kind: "index",
            name: "run_tool_tool",
            sql: "CREATE INDEX run_tool_tool ON run_tool(tool, project_id)",
        },
    ],
};
