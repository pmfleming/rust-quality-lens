//! Run history: a per-machine record of every rqlens run, kept to review the
//! lens's own performance and the effectiveness of its recommendations.
//!
//! The record lives in `runs.db`, separate from the evidence in `lens.db`.
//! Nothing reads it to pass or fail a project. Recording never fails a
//! command: problems become warnings on stderr. See `docs/run-history.md`.
//!
//! This module is the process-wide recorder. Commands hand it messages and
//! never wait on the database: a dedicated thread owns the connection, so a
//! database that cannot be opened (a read-only TursoBench session blocks
//! writers) costs the command at most a bounded wait at exit.
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::command_runner::CommandOutcome;
use crate::config::LensConfig;
use crate::store::Transaction;
use capture::{ProjectRef, capture};
use schema::{Run, RunCommand, RunInputChange, RunPhase, RunPolicy, Step};
use writer::{Message, work};

mod abandoned;
mod capture;
mod cli;
mod lifecycle;
mod project;
mod review;
mod schema;
mod store;
mod test_binaries;
mod writer;

pub(crate) use cli::run as command;
pub(crate) use schema::RunLimit;
pub(crate) use writer::Status;

/// Run-history database path, or `off` to record nothing.
pub(crate) const RUNS_DB_ENV: &str = "RQLENS_RUNS_DB";
/// Set for child processes, naming the run that started them.
pub(crate) const PARENT_RUN_ENV: &str = "RQLENS_PARENT_RUN";

pub(crate) fn config_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "record": {"type": "boolean", "default": true,
            "description": "Record this project's runs in the per-machine run history (never used by gates)."},
        "panel": {"type": "string", "minLength": 1,
            "description": "Name of the part of the project this configuration measures. Run history follows each panel's findings separately, so a run resolves only its own panel's findings."},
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

/// How long the command waits at exit for a database that has not opened.
const UNOPENED_WAIT: Duration = Duration::from_secs(3);
/// How long the command waits at exit for outstanding writes.
const WRITE_WAIT: Duration = Duration::from_secs(30);
/// Longest argument text kept per command.
const ARGUMENTS_LIMIT: usize = 500;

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

fn millis(elapsed: Duration) -> i64 {
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

/// Milliseconds from the start of the recorded run to `instant`.
fn offset(instant: Instant) -> Option<i64> {
    RECORDER
        .get()
        .map(|recorder| millis(instant.saturating_duration_since(recorder.started)))
}

/// The id of the run this process is recording, if any.
pub(crate) fn current_run_id() -> Option<&'static str> {
    RECORDER.get().map(|recorder| recorder.run_id.as_str())
}

/// Starts recording this process's run of `command`, unless run history is
/// switched off.
pub(crate) fn start(command: &str) {
    let Some(path) = database_path() else {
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
        parent_run_id: std::env::var(PARENT_RUN_ENV).ok(),
        command: command.to_string(),
        arguments: arguments(),
        working_directory: std::env::current_dir()
            .map(|directory| crate::util::normalize_slashes(&directory))
            .unwrap_or_default(),
        started_at: crate::clock::rfc3339(now),
        status: "running".into(),
        rqlens_version: env!("CARGO_PKG_VERSION").into(),
        rqlens_build: crate::util::build_identity().to_string(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        host: crate::util::host_name(),
        pid: i64::from(std::process::id()),
        ..Run::default()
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
fn recording() -> bool {
    RECORDER
        .get()
        .is_some_and(|recorder| recorder.sender.lock().is_ok_and(|sender| sender.is_some()))
}

/// Captures what `tool` just inserted into `transaction`, measured from the
/// inputs `fingerprint` describes; it is recorded as project state only if
/// the transaction commits.
pub(crate) fn published(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    fingerprint: &Value,
    tool: &str,
) {
    if !recording() {
        return;
    }
    let _capturing = phase("history-capture");
    let source_digest = fingerprint["source_digest"].as_str().map(str::to_string);
    send(match capture(transaction, config, source_digest, tool) {
        Ok(staged) => Message::Staged(Box::new(staged)),
        Err(error) => Message::Problem(format!("capturing {tool} for run history: {error:#}")),
    });
}

/// The input check at `checkpoint` found these files changed, as
/// (`added`, `removed` or `modified`, path).
pub(crate) fn inputs_changed(checkpoint: &str, changes: Vec<(&'static str, String)>) {
    if !recording() || changes.is_empty() {
        return;
    }
    let rows = changes.into_iter().map(|(change, path)| RunInputChange {
        path,
        change: change.into(),
        checkpoint: checkpoint.into(),
        ..RunInputChange::default()
    });
    send(Message::InputsChanged(rows.collect()));
}

/// `measure` starts producing `tool`; phases and commands until
/// [`tool_timed`] belong to it.
pub(crate) fn tool_started(tool: &str) {
    send(Message::ToolStarted(tool.to_string()));
}

/// How long `measure` spent producing and publishing `tool`.
pub(crate) fn tool_timed(tool: &str, elapsed: Duration) {
    send(Message::Timed {
        tool: tool.to_string(),
        duration_ms: millis(elapsed),
        ended_ms: offset(Instant::now()),
    });
}

/// Times one internal step of the run until dropped.
pub(crate) struct Phase {
    name: &'static str,
    started: Instant,
    detail: Option<String>,
    summed: bool,
}

impl Phase {
    /// Adds a short note, such as `cache hit`.
    pub(crate) fn detail(&mut self, detail: impl Into<String>) {
        self.detail = Some(detail.into());
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        let duration_ms = millis(self.started.elapsed());
        let started_ms = offset(self.started);
        send(if self.summed {
            Message::Summed {
                name: self.name,
                started_ms,
                duration_ms,
            }
        } else {
            Message::Step(Step::Phase(RunPhase {
                name: self.name.into(),
                duration_ms,
                detail: self.detail.take(),
                started_ms,
                ..RunPhase::default()
            }))
        });
    }
}

/// Starts timing the step `name`.
pub(crate) fn phase(name: &'static str) -> Phase {
    Phase {
        name,
        started: Instant::now(),
        detail: None,
        summed: false,
    }
}

/// Starts timing one of many short steps named `name`, such as a single
/// evidence read. They are written as one phase per tool when the run ends,
/// with their total time and count.
pub(crate) fn summed_phase(name: &'static str) -> Phase {
    Phase {
        name,
        started: Instant::now(),
        detail: None,
        summed: true,
    }
}

/// Records a child process the command runner finished.
pub(crate) fn record_command(outcome: &CommandOutcome) {
    if !recording() {
        return;
    }
    let arguments = outcome.command.get(1..).unwrap_or_default().join(" ");
    let duration_ms = i64::try_from(outcome.duration_ms).unwrap_or(i64::MAX);
    let binaries = test_binaries::of(outcome);
    send(Message::Step(Step::Command(
        RunCommand {
            // Helper binaries live under long cache paths; their name is enough.
            program: outcome
                .command
                .first()
                .map(|program| file_name(program))
                .unwrap_or_default(),
            arguments: truncated(arguments, ARGUMENTS_LIMIT),
            status: outcome.status.as_str().into(),
            exit_code: outcome.exit_code.map(i64::from),
            duration_ms,
            reason: outcome.reason.clone(),
            // The runner reports a command once it has ended.
            started_ms: offset(Instant::now())
                .map(|ended| ended.saturating_sub(duration_ms).max(0)),
            ..RunCommand::default()
        },
        binaries,
    )));
}

fn file_name(program: &str) -> String {
    std::path::Path::new(program).file_name().map_or_else(
        || program.into(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// `text` cut to at most `limit` bytes, marked with an ellipsis when cut.
fn truncated(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let end = (0..=limit)
            .rev()
            .find(|end| text.is_char_boundary(*end))
            .unwrap_or_default();
        text.truncate(end);
        text.push('…');
    }
    text
}

/// An evidence transaction committed.
pub(crate) fn committed(transaction: u64) {
    send(Message::Settled {
        transaction,
        published: true,
    });
}

/// An evidence transaction rolled back.
pub(crate) fn discarded(transaction: u64) {
    send(Message::Settled {
        transaction,
        published: false,
    });
}

/// Records the outcome `check` stored for `config`'s project.
pub(crate) fn policy_outcome(
    config: &LensConfig,
    outcome: &crate::schema::PolicyOutcome,
    rules: &[crate::schema::PolicyRule],
) {
    let exceeded = rules
        .iter()
        .filter(|rule| rule.status == "exceeded")
        .count();
    send(Message::Policy(
        ProjectRef::of(config),
        Box::new(RunPolicy {
            passed: outcome.passed,
            enabled_policies: outcome.enabled_policies.clone(),
            failed_policies: outcome.failed_policies.clone(),
            exceeded_rules: i64::try_from(exceeded).unwrap_or(i64::MAX),
            ..RunPolicy::default()
        }),
    ));
}

/// Records the limit results judged for `config`'s project, one per limit
/// and class of code.
pub(crate) fn limit_results(config: &LensConfig, limits: Vec<RunLimit>) {
    send(Message::Limits(ProjectRef::of(config), limits));
}

/// Records how the run ended and waits, boundedly, for the record to be
/// written. Problems are reported on stderr and never fail the command.
pub(crate) fn finish(status: Status, error: Option<String>) {
    let Some(recorder) = RECORDER.get() else {
        return;
    };
    send(Message::Finish {
        ended_at: crate::clock::now_rfc3339(),
        duration_ms: millis(recorder.started.elapsed()),
        finishing: Instant::now(),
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
    let wait = if recorder.opened.load(Ordering::SeqCst) {
        WRITE_WAIT
    } else {
        UNOPENED_WAIT
    };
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

#[cfg(test)]
mod tests {
    #[test]
    fn long_arguments_are_cut_on_a_character_boundary() {
        assert_eq!(super::truncated("abc".into(), 5), "abc");
        assert_eq!(super::truncated("aéb".into(), 2), "a…");
        assert_eq!(super::file_name("/cache/bin/rust_facts"), "rust_facts");
    }
}
