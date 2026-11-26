//! The process-wide recorder. Commands hand it messages and never wait on
//! the database: a dedicated thread owns the connection, so a database that
//! cannot be opened (a read-only TursoBench session blocks writers) costs the
//! command at most a bounded wait at exit.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use turso::Value;

use super::capture::{ProjectRef, Staged, capture, deterministic};
use super::lifecycle::{Sighting, follow};
use super::project::{Identity, identify};
use super::schema::{
    Outcome, OutcomeFile, Project, Run, RunCapability, RunCommand, RunGap, RunMetric, RunModule,
    RunPhase, RunPolicy, RunTool, SCHEMA,
};
use super::store::{Opened, RunStore};
use crate::config::LensConfig;
use crate::measurement::InputSnapshot;
use crate::store::Transaction;

/// How long the command waits at exit for a database that has not opened.
const UNOPENED_WAIT: Duration = Duration::from_secs(3);
/// How long the command waits at exit for outstanding writes.
const WRITE_WAIT: Duration = Duration::from_secs(30);

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Succeeded,
    Failed,
    Panicked,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Panicked => "panicked",
        }
    }
}

enum Message {
    Start(Box<Run>),
    Project(ProjectRef),
    Staged(Box<Staged>),
    /// How long `measure` spent producing and publishing a tool.
    Timed {
        tool: String,
        duration_ms: i64,
    },
    Committed(u64),
    Discarded(u64),
    Policy(Box<PolicyRecord>),
    /// Something could not be captured; reported when the run ends.
    Problem(String),
    /// `measure` started producing a tool.
    ToolStarted(String),
    Phase {
        name: &'static str,
        duration_ms: i64,
        detail: Option<String>,
    },
    Command(Box<CommandRecord>),
    Finish {
        ended_at: String,
        duration_ms: i64,
        status: Status,
        error: Option<String>,
    },
}

struct Recorder {
    run_id: String,
    path: PathBuf,
    started: Instant,
    sender: Mutex<Option<Sender<Message>>>,
    done: Mutex<Option<Receiver<std::result::Result<(), String>>>>,
    opened: Arc<AtomicBool>,
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

fn send(message: Message) {
    if let Some(recorder) = RECORDER.get()
        && let Ok(sender) = recorder.sender.lock()
        && let Some(sender) = sender.as_ref()
    {
        let _ = sender.send(message);
    }
}

/// The id of the run this process is recording, if any.
pub(crate) fn current_run_id() -> Option<&'static str> {
    RECORDER.get().map(|recorder| recorder.run_id.as_str())
}

/// Starts recording this process's run of `command`, unless run history is
/// switched off.
pub(crate) fn start(command: &str) {
    let Some(path) = super::database_path() else {
        return;
    };
    let now = crate::clock::now();
    let run_id = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:03}Z-{}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond(),
        std::process::id()
    );
    let run = Run {
        run_id: run_id.clone(),
        parent_run_id: std::env::var(super::PARENT_RUN_ENV).ok(),
        project_id: None,
        command: command.to_string(),
        arguments: arguments(),
        working_directory: std::env::current_dir()
            .map(|directory| crate::util::normalize_slashes(&directory))
            .unwrap_or_default(),
        started_at: crate::clock::rfc3339(now),
        ended_at: None,
        duration_ms: None,
        status: "running".into(),
        error: None,
        rqlens_version: env!("CARGO_PKG_VERSION").into(),
        rqlens_build: build_identity(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        host: hostname::get()
            .ok()
            .map(|host| host.to_string_lossy().into_owned()),
        pid: i64::from(std::process::id()),
        project_root: None,
        revision: None,
        dirty: None,
    };
    let (sender, messages) = channel();
    let (finished, done) = channel();
    let opened = Arc::new(AtomicBool::new(false));
    let recorder = Recorder {
        run_id,
        path: path.clone(),
        started: Instant::now(),
        sender: Mutex::new(Some(sender)),
        done: Mutex::new(Some(done)),
        opened: opened.clone(),
    };
    if RECORDER.set(recorder).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("rqlens-run-history".into())
        .spawn(move || {
            let result = work(&path, messages, &opened).map_err(|error| format!("{error:#}"));
            let _ = finished.send(result);
        });
    if spawned.is_ok() {
        send(Message::Start(Box::new(run)));
    }
}

/// Tells the recorder which project a loaded configuration measures.
pub(crate) fn project_loaded(config: &LensConfig) {
    send(Message::Project(ProjectRef::of(config)));
}

/// Whether this process records its run.
pub(crate) fn recording() -> bool {
    RECORDER
        .get()
        .is_some_and(|recorder| recorder.sender.lock().is_ok_and(|sender| sender.is_some()))
}

/// Captures what `tool` just inserted into `transaction`; it is recorded as
/// project state only if the transaction commits.
pub(crate) fn published(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    snapshot: &InputSnapshot,
    tool: &str,
) {
    if !recording() {
        return;
    }
    match capture(transaction, config, snapshot, tool) {
        Ok(staged) => send(Message::Staged(Box::new(staged))),
        Err(error) => send(Message::Problem(format!(
            "capturing {tool} for run history: {error:#}"
        ))),
    }
}

/// `measure` starts producing `tool`; phases and commands until
/// [`tool_timed`] belong to it.
pub(crate) fn tool_started(tool: &str) {
    send(Message::ToolStarted(tool.to_string()));
}

fn millis(elapsed: Duration) -> i64 {
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

/// Times one internal step of the run until dropped.
pub(crate) struct Phase {
    name: &'static str,
    started: Instant,
    detail: Option<String>,
}

impl Phase {
    /// Adds a short note, such as `cache hit`.
    pub(crate) fn detail(&mut self, detail: impl Into<String>) {
        self.detail = Some(detail.into());
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        send(Message::Phase {
            name: self.name,
            duration_ms: millis(self.started.elapsed()),
            detail: self.detail.take(),
        });
    }
}

/// Starts timing the step `name`.
pub(crate) fn phase(name: &'static str) -> Phase {
    Phase {
        name,
        started: Instant::now(),
        detail: None,
    }
}

/// A finished child process.
pub(crate) struct CommandRecord {
    program: String,
    arguments: String,
    status: &'static str,
    exit_code: Option<i64>,
    duration_ms: i64,
    reason: Option<String>,
}

/// Longest argument text kept per command.
const ARGUMENTS_LIMIT: usize = 500;

/// Records a child process the command runner finished.
pub(crate) fn command(outcome: &crate::command_runner::CommandOutcome) {
    if !recording() {
        return;
    }
    use crate::command_runner::CommandStatus;
    let mut arguments = outcome
        .command
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    if arguments.len() > ARGUMENTS_LIMIT {
        let mut end = ARGUMENTS_LIMIT;
        while !arguments.is_char_boundary(end) {
            end -= 1;
        }
        arguments.truncate(end);
        arguments.push('…');
    }
    send(Message::Command(Box::new(CommandRecord {
        // Helper binaries live under long cache paths; their name is enough.
        program: outcome
            .command
            .first()
            .map(|program| {
                std::path::Path::new(program).file_name().map_or_else(
                    || program.clone(),
                    |name| name.to_string_lossy().into_owned(),
                )
            })
            .unwrap_or_default(),
        arguments,
        status: match outcome.status {
            CommandStatus::Passed => "passed",
            CommandStatus::Failed => "failed",
            CommandStatus::Unavailable => "unavailable",
            CommandStatus::TimedOut => "timed-out",
        },
        exit_code: outcome.exit_code.map(i64::from),
        duration_ms: i64::try_from(outcome.duration_ms).unwrap_or(i64::MAX),
        reason: outcome.reason.clone(),
    })));
}

/// How long `measure` spent producing and publishing `tool`.
pub(crate) fn tool_timed(tool: &str, elapsed: Duration) {
    send(Message::Timed {
        tool: tool.to_string(),
        duration_ms: i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
    });
}

/// An evidence transaction committed.
pub(crate) fn committed(transaction: u64) {
    send(Message::Committed(transaction));
}

/// An evidence transaction rolled back.
pub(crate) fn discarded(transaction: u64) {
    send(Message::Discarded(transaction));
}

/// A `check` outcome.
pub(crate) struct PolicyRecord {
    project: ProjectRef,
    passed: bool,
    enabled_policies: String,
    failed_policies: String,
    exceeded_rules: i64,
}

/// Records the outcome `check` stored for `config`'s project.
pub(crate) fn policy_outcome(
    config: &LensConfig,
    outcome: &crate::schema::PolicyOutcome,
    rules: &[crate::schema::PolicyRule],
) {
    send(Message::Policy(Box::new(PolicyRecord {
        project: ProjectRef::of(config),
        passed: outcome.passed,
        enabled_policies: outcome.enabled_policies.clone(),
        failed_policies: outcome.failed_policies.clone(),
        exceeded_rules: rules
            .iter()
            .filter(|rule| rule.status == "exceeded")
            .count() as i64,
    })));
}

/// Records how the run ended and waits, boundedly, for the record to be
/// written. Problems are reported on stderr and never fail the command.
pub(crate) fn finish(status: Status, error: Option<String>) {
    let Some(recorder) = RECORDER.get() else {
        return;
    };
    let duration_ms = i64::try_from(recorder.started.elapsed().as_millis()).unwrap_or(i64::MAX);
    send(Message::Finish {
        ended_at: crate::clock::now_rfc3339(),
        duration_ms,
        status,
        error,
    });
    // Closing the channel lets the recorder finish once it has drained it.
    if let Ok(mut sender) = recorder.sender.lock() {
        sender.take();
    }
    let Some(done) = recorder.done.lock().ok().and_then(|mut done| done.take()) else {
        return;
    };
    let path = recorder.path.display();
    let opened = recorder.opened.load(Ordering::SeqCst);
    let wait = if opened { WRITE_WAIT } else { UNOPENED_WAIT };
    match done.recv_timeout(wait) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("rqlens: run history incomplete in {path}: {error}"),
        Err(_) if !recorder.opened.load(Ordering::SeqCst) => eprintln!(
            "rqlens: run not recorded: {path} did not open within {}s. A read-only TursoBench \
             session blocks writers; open the database read-write to keep recording.",
            wait.as_secs()
        ),
        Err(_) => eprintln!(
            "rqlens: run history still writing to {path} after {}s; the run stays unfinished",
            wait.as_secs()
        ),
    }
}

/// The command line after the program name, quoting arguments that contain
/// whitespace.
fn arguments() -> String {
    std::env::args()
        .skip(1)
        .map(|argument| {
            if argument.is_empty() || argument.chars().any(char::is_whitespace) {
                format!("'{argument}'")
            } else {
                argument
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Distinguishes builds of one version by the executable's size and
/// modification time.
fn build_identity() -> String {
    std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|metadata| {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|age| age.as_nanos())
                .unwrap_or_default();
            crate::util::stable_hash(&format!("{}\0{modified}", metadata.len()))
        })
        .unwrap_or_else(|_| "unknown".into())
}

fn work(path: &std::path::Path, messages: Receiver<Message>, opened: &AtomicBool) -> Result<()> {
    let opened_store = RunStore::open(path, &SCHEMA)?;
    opened_store.report_moved(path);
    let Opened { store, .. } = opened_store;
    opened.store(true, Ordering::SeqCst);
    let mut state = State {
        store,
        run: None,
        forgotten: false,
        identities: BTreeMap::new(),
        pending: Vec::new(),
        ordinal: 0,
        steps: 0,
        current_tool: None,
    };
    let mut first_error = None;
    for message in messages {
        if let Err(error) = state.handle(message) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// The recorder thread's view of the run.
struct State {
    store: RunStore,
    run: Option<Run>,
    /// The run's project opted out with `[runs] record = false`.
    forgotten: bool,
    identities: BTreeMap<PathBuf, Identity>,
    /// Publications whose evidence transaction has not ended yet.
    pending: Vec<Staged>,
    /// Publications written so far in this run.
    ordinal: i64,
    /// Phases and commands written so far in this run.
    steps: i64,
    /// The tool `measure` is producing.
    current_tool: Option<String>,
}

impl State {
    fn handle(&mut self, message: Message) -> Result<()> {
        if self.forgotten {
            return Ok(());
        }
        match message {
            Message::Start(run) => {
                self.store.upsert(std::slice::from_ref(&*run), &[])?;
                self.run = Some(*run);
            }
            Message::Project(project) => self.project(&project)?,
            Message::Staged(staged) => {
                if staged.project.record {
                    self.pending.push(*staged);
                }
            }
            Message::ToolStarted(tool) => self.current_tool = Some(tool),
            Message::Phase {
                name,
                duration_ms,
                detail,
            } => self.step(|run_id, ordinal, tool| {
                Step::Phase(RunPhase {
                    run_id,
                    ordinal,
                    name: name.into(),
                    tool,
                    duration_ms,
                    detail,
                })
            })?,
            Message::Command(command) => self.step(|run_id, ordinal, tool| {
                Step::Command(RunCommand {
                    run_id,
                    ordinal,
                    tool,
                    program: command.program,
                    arguments: command.arguments,
                    status: command.status.into(),
                    exit_code: command.exit_code,
                    duration_ms: command.duration_ms,
                    reason: command.reason,
                })
            })?,
            Message::Timed { tool, duration_ms } => {
                self.current_tool = None;
                if let Some(staged) = self
                    .pending
                    .iter_mut()
                    .rev()
                    .find(|staged| staged.tool == tool && staged.duration_ms.is_none())
                {
                    staged.duration_ms = Some(duration_ms);
                }
            }
            Message::Committed(transaction) => self.settle(transaction, true)?,
            Message::Discarded(transaction) => self.settle(transaction, false)?,
            Message::Policy(policy) => self.policy(*policy)?,
            Message::Problem(problem) => anyhow::bail!(problem),
            Message::Finish {
                ended_at,
                duration_ms,
                status,
                error,
            } => {
                // A transaction that never ended published nothing.
                for staged in std::mem::take(&mut self.pending) {
                    self.publication(staged, false)?;
                }
                if let Some(run) = self.run.as_mut() {
                    run.ended_at = Some(ended_at);
                    run.duration_ms = Some(duration_ms);
                    run.status = status.name().into();
                    run.error = error;
                    self.store.upsert(std::slice::from_ref(run), &[])?;
                }
            }
        }
        Ok(())
    }

    /// Writes one phase or command, numbered in the order they ended.
    fn step(&mut self, build: impl FnOnce(String, i64, Option<String>) -> Step) -> Result<()> {
        let Some(run_id) = self.run.as_ref().map(|run| run.run_id.clone()) else {
            return Ok(());
        };
        self.steps += 1;
        match build(run_id, self.steps, self.current_tool.clone()) {
            Step::Phase(phase) => self.store.upsert(&[phase], &[]),
            Step::Command(command) => self.store.upsert(&[command], &[]),
        }
    }

    /// Upserts the project's row and returns its identity.
    fn ensure_project(&mut self, project: &ProjectRef) -> Result<Identity> {
        let identity = self
            .identities
            .entry(project.root.clone())
            .or_insert_with(|| identify(&project.root))
            .clone();
        let now = crate::clock::now_rfc3339();
        self.store.upsert(
            &[Project {
                project_id: identity.project_id.clone(),
                name: project.name.clone(),
                root_commit: identity.root_commit.clone(),
                relative_root: identity.relative_root.clone(),
                path: crate::util::normalize_slashes(&project.root),
                first_seen: now.clone(),
                last_seen: now,
            }],
            &["first_seen"],
        )?;
        Ok(identity)
    }

    fn project(&mut self, project: &ProjectRef) -> Result<()> {
        let first = self
            .run
            .as_ref()
            .is_some_and(|run| run.project_id.is_none());
        if !project.record {
            if first {
                // The run's own project opted out: keep nothing of this run.
                self.forget()?;
            }
            return Ok(());
        }
        let identity = self.ensure_project(project)?;
        if first && let Some(run) = self.run.as_mut() {
            run.project_id = Some(identity.project_id);
            run.project_root = Some(crate::util::normalize_slashes(&project.root));
            run.revision = identity.revision;
            run.dirty = identity.dirty;
            self.store.upsert(std::slice::from_ref(run), &[])?;
        }
        Ok(())
    }

    /// Writes the publications of an ended evidence transaction.
    fn settle(&mut self, transaction: u64, published: bool) -> Result<()> {
        let (ended, pending) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|staged| staged.transaction == transaction);
        self.pending = pending;
        let ended: Vec<Staged> = ended;
        for staged in ended {
            self.publication(staged, published)?;
        }
        Ok(())
    }

    fn publication(&mut self, staged: Staged, published: bool) -> Result<()> {
        let Some(run_id) = self.run.as_ref().map(|run| run.run_id.clone()) else {
            return Ok(());
        };
        let identity = self.ensure_project(&staged.project)?;
        let project_id = identity.project_id.clone();
        self.ordinal += 1;
        let ordinal = self.ordinal;
        let tool = RunTool {
            run_id: run_id.clone(),
            ordinal,
            tool: staged.tool.clone(),
            project_id: Some(project_id.clone()),
            store: staged.store,
            published,
            complete: staged.complete,
            deterministic: deterministic(&staged.tool),
            duration_ms: staged.duration_ms,
            row_count: staged.row_count,
            rows_digest: staged.rows_digest,
            input_digest: staged.input_digest,
            config_digest: staged.config_digest.clone(),
            rustc_version: staged.rustc_version,
        };
        let gaps = staged
            .gaps
            .into_iter()
            .zip(0..)
            .map(|((kind, detail), gap)| RunGap {
                run_id: run_id.clone(),
                ordinal,
                gap,
                kind,
                detail,
            })
            .collect::<Vec<_>>();
        let metrics = staged
            .metrics
            .into_iter()
            .map(|(name, value)| RunMetric {
                run_id: run_id.clone(),
                ordinal,
                name,
                value,
            })
            .collect::<Vec<_>>();
        let modules = staged
            .modules
            .into_iter()
            .map(|module| RunModule {
                run_id: run_id.clone(),
                project_id: project_id.clone(),
                path: module.path,
                module_key: Some(module.module_key),
                sloc: i64::try_from(module.sloc).ok(),
                functions: module.function_count.and_then(|n| i64::try_from(n).ok()),
                cyclomatic_max: module.cyclomatic_max.and_then(|n| i64::try_from(n).ok()),
                cognitive_max: module.cognitive_max.and_then(|n| i64::try_from(n).ok()),
                score: module.score,
                risk_level: Some(module.risk_level),
                line_coverage_percent: None,
            })
            .collect::<Vec<_>>();
        let coverage = staged
            .coverage
            .into_iter()
            .map(|(path, percent)| RunModule {
                run_id: run_id.clone(),
                project_id: project_id.clone(),
                path,
                module_key: None,
                sloc: None,
                functions: None,
                cyclomatic_max: None,
                cognitive_max: None,
                score: None,
                risk_level: None,
                line_coverage_percent: Some(percent),
            })
            .collect::<Vec<_>>();
        let at = crate::clock::now_rfc3339();
        let build = self
            .run
            .as_ref()
            .map(|run| run.rqlens_build.clone())
            .unwrap_or_default();
        let capabilities = staged
            .capabilities
            .into_iter()
            .map(|capability| RunCapability {
                run_id: run_id.clone(),
                project_id: project_id.clone(),
                capability: capability.capability,
                tier: capability.tier,
                applicable: capability.applicable,
                status: capability.status,
                gate: capability.gate,
                changed_percent: capability.changed_percent,
                detail: capability.detail,
            })
            .collect::<Vec<_>>();
        let (outcomes, outcome_files) = outcome_rows(&identity, &run_id, staged.outcomes);
        let sighting = Sighting {
            project_id: &project_id,
            root: &staged.project.root,
            tool: &staged.tool,
            run_id: &run_id,
            at: &at,
            build: &build,
            config_digest: staged.config_digest.as_deref(),
            complete: staged.complete == Some(true),
        };
        self.store.transaction(|store| {
            store.upsert(&[tool], &[])?;
            store.upsert(&gaps, &[])?;
            if published {
                // State only counts once it reached the evidence store.
                store.upsert(&metrics, &[])?;
                store.upsert(&modules, &["line_coverage_percent"])?;
                store.upsert(&coverage, HOTSPOT_COLUMNS)?;
                store.upsert(&capabilities, &[])?;
                store.upsert(&outcomes, &["first_run_id"])?;
                store.upsert(&outcome_files, &[])?;
                follow(store, &sighting, staged.findings)?;
            }
            Ok(())
        })
    }

    fn policy(&mut self, policy: PolicyRecord) -> Result<()> {
        let Some(run_id) = self.run.as_ref().map(|run| run.run_id.clone()) else {
            return Ok(());
        };
        if !policy.project.record {
            return Ok(());
        }
        let project_id = self.ensure_project(&policy.project)?.project_id;
        self.store.upsert(
            &[RunPolicy {
                run_id,
                project_id,
                passed: policy.passed,
                enabled_policies: policy.enabled_policies,
                failed_policies: policy.failed_policies,
                exceeded_rules: policy.exceeded_rules,
            }],
            &[],
        )
    }

    fn forget(&mut self) -> Result<()> {
        self.forgotten = true;
        self.pending.clear();
        let Some(run) = self.run.take() else {
            return Ok(());
        };
        // Children first, so foreign keys hold; loading the configuration
        // already ran commands before the project said to record nothing.
        self.store.transaction(|store| {
            for table in RUN_CHILDREN.iter().chain(&["run"]) {
                store.execute(
                    &format!("DELETE FROM \"{table}\" WHERE run_id = ?1"),
                    vec![Value::Text(run.run_id.clone())],
                )?;
            }
            Ok(())
        })
    }
}

/// Tables holding one run's own rows, children before parents.
const RUN_CHILDREN: [&str; 8] = [
    "run_gap",
    "run_metric",
    "run_tool",
    "run_module",
    "run_policy",
    "run_capability",
    "run_phase",
    "run_command",
];

enum Step {
    Phase(RunPhase),
    Command(RunCommand),
}

/// Outcome commits and the modules each touched.
/// Outcome paths come from `git log`, relative to the repository; findings
/// are relative to the project, which may be a subdirectory.
fn outcome_rows(
    identity: &Identity,
    run_id: &str,
    outcomes: Vec<crate::schema::RepositoryOutcome>,
) -> (Vec<Outcome>, Vec<OutcomeFile>) {
    let project_id = identity.project_id.as_str();
    let prefix = identity
        .relative_root
        .as_deref()
        .filter(|root| *root != ".")
        .map(|root| format!("{root}/"));
    let mut files = Vec::new();
    let outcomes = outcomes
        .into_iter()
        .map(|outcome| {
            files.extend(
                outcome
                    .paths
                    .lines()
                    .filter(|path| path.ends_with(".rs"))
                    .filter_map(|path| match &prefix {
                        Some(prefix) => path.strip_prefix(prefix.as_str()),
                        None => Some(path),
                    })
                    .map(|path| OutcomeFile {
                        project_id: project_id.into(),
                        commit_hash: outcome.commit.clone(),
                        kind: outcome.kind.clone(),
                        path: path.into(),
                    }),
            );
            Outcome {
                project_id: project_id.into(),
                commit_hash: outcome.commit,
                kind: outcome.kind,
                timestamp: outcome.timestamp,
                subject: outcome.subject,
                evidence_class: outcome.evidence_class,
                first_run_id: run_id.into(),
            }
        })
        .collect();
    (outcomes, files)
}

/// `run_module` columns that only hotspots fill, kept when coverage merges in.
const HOTSPOT_COLUMNS: &[&str] = &[
    "module_key",
    "sloc",
    "functions",
    "cyclomatic_max",
    "cognitive_max",
    "score",
    "risk_level",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn state(path: &std::path::Path) -> Result<State> {
        Ok(State {
            store: RunStore::open(path, &SCHEMA)?.store,
            run: None,
            forgotten: false,
            identities: BTreeMap::new(),
            pending: Vec::new(),
            ordinal: 0,
            steps: 0,
            current_tool: None,
        })
    }

    fn run(run_id: &str) -> Box<Run> {
        Box::new(Run {
            run_id: run_id.into(),
            parent_run_id: None,
            project_id: None,
            command: "measure".into(),
            arguments: "measure all".into(),
            working_directory: "/".into(),
            started_at: "2026-11-26T00:00:00Z".into(),
            ended_at: None,
            duration_ms: None,
            status: "running".into(),
            error: None,
            rqlens_version: "0".into(),
            rqlens_build: "b".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            host: None,
            pid: 1,
            project_root: None,
            revision: None,
            dirty: None,
        })
    }

    fn staged(transaction: u64, tool: &str, root: &std::path::Path) -> Box<Staged> {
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
        let mut state = state(&directory.path().join("runs.db"))?;
        state.handle(Message::Start(run("r1")))?;
        state.handle(Message::Staged(staged(1, "hotspots", &root)))?;
        state.handle(Message::Timed {
            tool: "hotspots".into(),
            duration_ms: 5,
        })?;
        state.handle(Message::Staged(staged(2, "clones", &root)))?;
        state.handle(Message::Staged(staged(3, "map", &root)))?;
        state.handle(Message::Committed(1))?;
        state.handle(Message::Discarded(2))?;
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
}
