//! Every run-history table, declared once. New columns go at the end of a
//! struct and must be `Option`, so existing databases extend in place.
use serde::{Deserialize, Serialize};

use anyhow::Result;

use super::store::{Derived, Parent, Record, RecordSpec, RunStore, Schema};
use super::test_binaries::RunTestBinary;

/// One measured project, keyed so it survives moving or re-cloning the
/// checkout: the repository's root commit plus the project's directory inside
/// it, or the canonical path outside Git; and the panel, when it has one.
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
    /// The part of the project its configuration measures (`[runs] panel`).
    /// Not `finding.scope`, which tells production from test code.
    pub(crate) panel: Option<String>,
}

impl Record for Project {
    const NAME: &'static str = "project";
    const KEY: &'static [&'static str] = &["project_id"];
}

/// One rqlens invocation. `status` is `running` until the command ends, then
/// `succeeded`, `failed` or `panicked`. A run whose process ended without
/// recording that (killed, or the machine stopped) becomes `abandoned` when
/// a later run or `rqlens runs` on the same host finds the process gone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// Milliseconds of `duration_ms` that no phase, tool or child command
    /// covered: in-process work that nothing names yet.
    pub(crate) unaccounted_ms: Option<i64>,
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// The project's settings, ignoring where it is checked out and where
    /// its evidence goes.
    pub(crate) config_digest: Option<String>,
    pub(crate) rustc_version: Option<String>,
    /// Digest of the measured source files by project-relative path and
    /// content: equal for the same code whatever the checkout, commit or
    /// uncommitted state, so it tells two dirty states apart and matches a
    /// dirty run with the commit that later recorded it.
    pub(crate) source_digest: Option<String>,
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// One metric limit judged for one class of code in a run of `check`,
/// `enforce` or `verify`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunLimit {
    pub(crate) run_id: String,
    pub(crate) project_id: String,
    pub(crate) limit_id: String,
    /// `project`, `inline_tests` or `external_tests`.
    pub(crate) class: String,
    /// `passed`, `exceeded` or `incomplete`.
    pub(crate) status: String,
    /// Subjects beyond it are reported.
    pub(crate) warning_value: f64,
    /// Subjects beyond it fail `enforce`; empty when none do.
    pub(crate) blocking_value: Option<f64>,
    /// The worst subject's value, or the class's value.
    pub(crate) observed: Option<f64>,
    /// Subjects beyond the warning value.
    pub(crate) exceeded: i64,
    /// Of those, the subjects beyond the blocking value.
    pub(crate) blocking: i64,
    /// The worst subject beyond the warning value.
    pub(crate) worst: Option<String>,
    /// The measured mean module locality, when accepted shared modules
    /// raised the mean judged (`observed`); empty otherwise.
    pub(crate) measured: Option<f64>,
    /// How many shared modules were accepted, and the points excused.
    pub(crate) shared_modules: Option<i64>,
    pub(crate) excused: Option<f64>,
}

impl Record for RunLimit {
    const NAME: &'static str = "run_limit";
    const KEY: &'static [&'static str] = &["run_id", "project_id", "limit_id", "class"];
    const PARENTS: &'static [Parent] = &[RUN, PROJECT];
}

/// A finding the lens reported for a project, followed across runs by its
/// lens identity. `status` is `open` until a run of its tool that measured
/// its file fully stops reporting it, then `resolved`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) project_id: String,
    pub(crate) finding_id: String,
    pub(crate) tool: String,
    pub(crate) rule_id: String,
    pub(crate) severity: String,
    pub(crate) path: Option<String>,
    pub(crate) line: Option<i64>,
    pub(crate) module_key: Option<String>,
    pub(crate) message: String,
    pub(crate) identity_version: String,
    pub(crate) status: String,
    pub(crate) first_run_id: String,
    pub(crate) first_seen: String,
    /// The latest run that reported it.
    pub(crate) last_run_id: String,
    pub(crate) last_seen: String,
    pub(crate) resolved_run_id: Option<String>,
    pub(crate) resolved_at: Option<String>,
    /// Why it stopped being reported: `fixed` (its file changed), `removed`
    /// (its file is gone), `config_changed`, `lens_changed` (another rqlens
    /// build) or `other_change` (none of those; for example a fix elsewhere).
    pub(crate) resolution: Option<String>,
    /// Digest of its file when last reported.
    pub(crate) path_digest: Option<String>,
    pub(crate) last_config_digest: Option<String>,
    pub(crate) last_build: String,
    /// `production` or `test` code, for tools that tell them apart.
    pub(crate) scope: Option<String>,
    /// Whether policy counts it when last reported. Advisory findings, such
    /// as `unwrap` in test code, stay visible but outside policy.
    pub(crate) policy_selected: Option<bool>,
}

impl Record for Finding {
    const NAME: &'static str = "finding";
    const KEY: &'static [&'static str] = &["project_id", "finding_id"];
    const PARENTS: &'static [Parent] = &[
        PROJECT,
        Parent {
            columns: &["first_run_id"],
            table: "run",
            references: &["run_id"],
        },
        Parent {
            columns: &["last_run_id"],
            table: "run",
            references: &["run_id"],
        },
        Parent {
            columns: &["resolved_run_id"],
            table: "run",
            references: &["run_id"],
        },
    ];
}

/// A change in a finding's life: `opened`, `resolved`, `reopened` or
/// `severity_changed`, at most one per run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FindingEvent {
    pub(crate) project_id: String,
    pub(crate) finding_id: String,
    pub(crate) run_id: String,
    pub(crate) kind: String,
    pub(crate) severity: String,
    pub(crate) resolution: Option<String>,
    pub(crate) at: String,
}

impl Record for FindingEvent {
    const NAME: &'static str = "finding_event";
    const KEY: &'static [&'static str] = &["project_id", "finding_id", "run_id"];
    const PARENTS: &'static [Parent] = &[
        Parent {
            columns: &["project_id", "finding_id"],
            table: "finding",
            references: &["project_id", "finding_id"],
        },
        RUN,
    ];
}

/// One RQL capability's adoption state in a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunCapability {
    pub(crate) run_id: String,
    pub(crate) project_id: String,
    pub(crate) capability: String,
    pub(crate) tier: String,
    pub(crate) applicable: bool,
    pub(crate) status: String,
    pub(crate) gate: String,
    pub(crate) changed_percent: Option<f64>,
    pub(crate) detail: Option<String>,
}

impl Record for RunCapability {
    const NAME: &'static str = "run_capability";
    const KEY: &'static [&'static str] = &["run_id", "project_id", "capability"];
    const PARENTS: &'static [Parent] = &[RUN, PROJECT];
}

/// A defect, revert or security commit `rqlens outcomes` found, kept so
/// later reviews can ask whether the lens had flagged its modules.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Outcome {
    pub(crate) project_id: String,
    pub(crate) commit_hash: String,
    pub(crate) kind: String,
    pub(crate) timestamp: Option<String>,
    pub(crate) subject: Option<String>,
    /// `repository-inferred` or `reviewed-label`.
    pub(crate) evidence_class: String,
    pub(crate) first_run_id: String,
}

impl Record for Outcome {
    const NAME: &'static str = "outcome";
    const KEY: &'static [&'static str] = &["project_id", "commit_hash", "kind"];
    const PARENTS: &'static [Parent] = &[
        PROJECT,
        Parent {
            columns: &["first_run_id"],
            table: "run",
            references: &["run_id"],
        },
    ];
}

/// A Rust file an outcome commit touched, relative to the project root.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OutcomeFile {
    pub(crate) project_id: String,
    pub(crate) commit_hash: String,
    pub(crate) kind: String,
    pub(crate) path: String,
}

impl Record for OutcomeFile {
    const NAME: &'static str = "outcome_file";
    const KEY: &'static [&'static str] = &["project_id", "commit_hash", "kind", "path"];
    const PARENTS: &'static [Parent] = &[Parent {
        columns: &["project_id", "commit_hash", "kind"],
        table: "outcome",
        references: &["project_id", "commit_hash", "kind"],
    }];
}

/// Time spent in one internal step of a run, such as loading the
/// configuration, extracting source facts or waiting for the evidence lock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunPhase {
    pub(crate) run_id: String,
    pub(crate) ordinal: i64,
    pub(crate) name: String,
    /// The tool `measure` was producing at the time, if any.
    pub(crate) tool: Option<String>,
    pub(crate) duration_ms: i64,
    /// For example `cache hit` or the helper built.
    pub(crate) detail: Option<String>,
    /// Milliseconds after the run started; empty for a phase summed over
    /// many short steps, such as `evidence-read`.
    pub(crate) started_ms: Option<i64>,
}

impl Record for RunPhase {
    const NAME: &'static str = "run_phase";
    const KEY: &'static [&'static str] = &["run_id", "ordinal"];
    const PARENTS: &'static [Parent] = &[RUN];
}

/// A child process the run started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunCommand {
    pub(crate) run_id: String,
    pub(crate) ordinal: i64,
    pub(crate) tool: Option<String>,
    pub(crate) program: String,
    /// The arguments, shortened when long.
    pub(crate) arguments: String,
    /// `passed`, `failed`, `unavailable` or `timed-out`.
    pub(crate) status: String,
    pub(crate) exit_code: Option<i64>,
    pub(crate) duration_ms: i64,
    pub(crate) reason: Option<String>,
    /// Milliseconds after the run started.
    pub(crate) started_ms: Option<i64>,
}

impl Record for RunCommand {
    const NAME: &'static str = "run_command";
    const KEY: &'static [&'static str] = &["run_id", "ordinal"];
    const PARENTS: &'static [Parent] = &[RUN];
}

/// A finished phase or child process, numbered and keyed when written.
pub(super) enum Step {
    Phase(RunPhase),
    /// A child process, and the test binaries it ran ([`RunTestBinary`]).
    Command(RunCommand, Vec<RunTestBinary>),
}

impl Step {
    /// When it started, after the run did, and how long it took.
    pub(super) fn span(&self) -> (Option<i64>, i64) {
        match self {
            Self::Phase(phase) => (phase.started_ms, phase.duration_ms),
            Self::Command(command, _) => (command.started_ms, command.duration_ms),
        }
    }

    pub(super) fn write(
        self,
        store: &RunStore,
        run_id: String,
        ordinal: i64,
        tool: Option<String>,
    ) -> Result<()> {
        match self {
            Self::Phase(phase) => store.upsert(
                &[RunPhase {
                    run_id,
                    ordinal,
                    tool,
                    ..phase
                }],
                &[],
            ),
            Self::Command(command, binaries) => {
                let binaries = binaries.into_iter().map(|binary| RunTestBinary {
                    run_id: run_id.clone(),
                    command_ordinal: ordinal,
                    ..binary
                });
                let binaries = binaries.collect::<Vec<_>>();
                let command = RunCommand {
                    run_id,
                    ordinal,
                    tool,
                    ..command
                };
                store.upsert(&[command], &[])?;
                store.upsert(&binaries, &[])
            }
        }
    }
}

/// A quality input file that changed while the run measured, which stopped
/// it. At most twenty per run; the run's error counts the rest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunInputChange {
    pub(crate) run_id: String,
    /// Relative to the project when inside it.
    pub(crate) path: String,
    /// `added`, `removed` or `modified`.
    pub(crate) change: String,
    /// The check that found it, such as `before publishing`.
    pub(crate) checkpoint: String,
}

impl Record for RunInputChange {
    const NAME: &'static str = "run_input_change";
    const KEY: &'static [&'static str] = &["run_id", "path"];
    const PARENTS: &'static [Parent] = &[RUN];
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
        RecordSpec::of::<RunLimit>(),
        RecordSpec::of::<Finding>(),
        RecordSpec::of::<FindingEvent>(),
        RecordSpec::of::<RunCapability>(),
        RecordSpec::of::<Outcome>(),
        RecordSpec::of::<OutcomeFile>(),
        RecordSpec::of::<RunPhase>(),
        RecordSpec::of::<RunCommand>(),
        RecordSpec::of::<RunTestBinary>(),
        RecordSpec::of::<RunInputChange>(),
    ],
    derived: &[INDEXES, super::review::VIEWS],
};

const INDEXES: &[Derived] = &[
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
    Derived {
        kind: "index",
        name: "finding_tool",
        sql: "CREATE INDEX finding_tool ON finding(project_id, tool, status)",
    },
    Derived {
        kind: "index",
        name: "finding_path",
        sql: "CREATE INDEX finding_path ON finding(project_id, path)",
    },
    Derived {
        kind: "index",
        name: "run_module_path",
        sql: "CREATE INDEX run_module_path ON run_module(project_id, path)",
    },
];

/// Values of `finding.status`.
pub(crate) mod finding_status {
    pub(crate) const OPEN: &str = "open";
    pub(crate) const RESOLVED: &str = "resolved";
    #[cfg(test)]
    pub(crate) const ALL: &[&str] = &[OPEN, RESOLVED];
}

/// Values of `finding_event.kind`.
pub(crate) mod event_kind {
    pub(crate) const OPENED: &str = "opened";
    pub(crate) const RESOLVED: &str = "resolved";
    pub(crate) const REOPENED: &str = "reopened";
    pub(crate) const SEVERITY_CHANGED: &str = "severity-changed";
    #[cfg(test)]
    pub(crate) const ALL: &[&str] = &[OPENED, RESOLVED, REOPENED, SEVERITY_CHANGED];
}

/// Values of `finding.resolution` and `finding_event.resolution`, in order
/// of precedence.
pub(crate) mod resolution {
    pub(crate) const REMOVED: &str = "removed";
    pub(crate) const LENS_CHANGED: &str = "lens-changed";
    pub(crate) const CONFIG_CHANGED: &str = "config-changed";
    pub(crate) const FIXED: &str = "fixed";
    pub(crate) const OTHER_CHANGE: &str = "other-change";
    #[cfg(test)]
    pub(crate) const ALL: &[&str] = &[REMOVED, LENS_CHANGED, CONFIG_CHANGED, FIXED, OTHER_CHANGE];
}

/// The values of each enumerated text column the review views compare
/// against. The columns are free text, so a view comparing against a
/// misspelt value would silently count nothing; a test checks every literal
/// the views compare a column with against this list.
#[cfg(test)]
pub(crate) const VOCABULARY: &[(&str, &str, &[&str])] = &[
    // `running` from the recorder, `abandoned` from `abandoned::mark`, the
    // rest from `writer::Status`.
    (
        "run",
        "status",
        &["running", "succeeded", "failed", "panicked", "abandoned"],
    ),
    // The first argument as given, which can be anything; only the
    // subcommands the views compare with are listed.
    ("run", "command", &["measure"]),
    // `CommandStatus`.
    (
        "run_command",
        "status",
        &["passed", "failed", "unavailable", "timed-out"],
    ),
    ("finding", "status", finding_status::ALL),
    ("finding", "resolution", resolution::ALL),
    ("finding_event", "kind", event_kind::ALL),
    ("finding_event", "resolution", resolution::ALL),
    // The hotspots producer's `risk_level`.
    (
        "run_module",
        "risk_level",
        &["normal", "watch", "high", "extreme", "unknown"],
    ),
];
