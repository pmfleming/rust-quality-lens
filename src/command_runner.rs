//! Bounded command execution using safe standard-library and rustix APIs.
//!
//! # Process-control decision
//!
//! Retain these safe wrappers rather than introducing direct unsafe OS calls.
//! Unix process groups support descendant cleanup, but are not a sandbox against
//! descendants that deliberately escape the group. Windows tree cleanup remains
//! best effort via `taskkill`; this limitation is accepted, not a guarantee that
//! every descendant is terminated. Require native Windows validation before
//! promising stronger cleanup guarantees. This decision does not establish the
//! soundness of dependency internals or cross-platform runtime correctness.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

mod capture;
mod exit;
/// Keep failed execution/decoding evidence explicit instead of substituting zero.
pub(crate) fn observed_result<T>(
    result: anyhow::Result<T>,
    missing: &mut Vec<String>,
) -> Option<T> {
    result.map_err(|error| missing.push(error.to_string())).ok()
}

mod cargo;
pub(crate) use cargo::{CargoArtifact, cargo_artifacts};
#[cfg(test)]
mod tests;

const DEFAULT_OUTPUT_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum CommandStatus {
    Passed,
    Failed,
    #[default]
    Unavailable,
    TimedOut,
}

impl CommandStatus {
    /// The status as it appears in evidence.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Unavailable => "unavailable",
            Self::TimedOut => "timed-out",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct CommandOutcome {
    pub(crate) status: CommandStatus,
    pub(crate) command: Vec<String>,
    pub(crate) working_directory: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) duration_ms: u128,
    pub(crate) stdout_tail: String,
    pub(crate) stderr_tail: String,
    pub(crate) stdout_truncated: bool,
    pub(crate) stderr_truncated: bool,
    pub(crate) reason: Option<String>,
    #[serde(skip)]
    pub(crate) stdout: String,
    #[serde(skip)]
    pub(crate) stderr: String,
    /// When the command started (RFC 3339).
    #[serde(skip)]
    pub(crate) started_at: String,
    /// The run-history run that started it, when one was recorded.
    #[serde(skip)]
    pub(crate) run: Option<String>,
}

impl CommandOutcome {
    /// A completed observation may be a verified failure, but never a timeout,
    /// spawn/capture failure, or truncated report.
    pub(crate) fn completed(&self) -> bool {
        matches!(self.status, CommandStatus::Passed | CommandStatus::Failed)
            && self.exit_code.is_some()
            && self.reason.is_none()
            && !self.stdout_truncated
            && !self.stderr_truncated
    }
}

pub(crate) struct CommandRequest<'a> {
    pub(crate) program: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) current_dir: &'a Path,
    pub(crate) environment: BTreeMap<String, String>,
    pub(crate) timeout: Duration,
    pub(crate) tail_lines: usize,
    pub(crate) max_output_bytes: u64,
}

impl<'a> CommandRequest<'a> {
    pub(crate) fn new(program: &'a str, args: &'a [String], current_dir: &'a Path) -> Self {
        Self {
            program,
            args,
            current_dir,
            environment: BTreeMap::new(),
            timeout: Duration::from_mins(10),
            tail_lines: 40,
            max_output_bytes: DEFAULT_OUTPUT_LIMIT,
        }
    }

    /// A command run in the project root within its verification timeout.
    pub(crate) fn in_project(
        config: &'a crate::config::LensConfig,
        program: &'a str,
        args: &'a [String],
    ) -> Self {
        let mut request = Self::new(program, args, &config.project_root);
        request.timeout = Duration::from_secs(config.verification.timeout_seconds);
        request
    }
}

pub(crate) fn run(request: CommandRequest<'_>) -> CommandOutcome {
    run_as(request, &ChildContext::current())
}

/// Runs `request` with `child` added to its environment.
fn run_as(request: CommandRequest<'_>, child: &ChildContext) -> CommandOutcome {
    let mut command = Command::new(request.program);
    command
        .args(request.args)
        .current_dir(request.current_dir)
        .envs(&request.environment);
    execute(
        &mut command,
        child,
        request.timeout,
        request.max_output_bytes,
        request.tail_lines,
    )
}

/// What [`execute`] adds to every child's environment: the evidence store
/// this process is writing and its run in run history. Both are state of the
/// whole process, so a command reads them once, before it starts.
#[derive(Clone, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct ChildContext {
    store: Option<PathBuf>,
    run: Option<&'static str>,
}

impl ChildContext {
    fn current() -> Self {
        Self {
            store: crate::store::writing(),
            run: crate::runs::current_run_id(),
        }
    }

    fn apply(&self, command: &mut Command) {
        if let Some(store) = &self.store {
            command.env(crate::store::ACTIVE_STORE_ENV, store);
        }
        if let Some(run) = self.run {
            command.env(crate::runs::PARENT_RUN_ENV, run);
        }
    }
}

/// Everything about a request that decides what its command observes and
/// how it is bounded: program, arguments, working directory, added
/// environment, timeout and output bounds.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct RequestKey {
    program: String,
    args: Vec<String>,
    current_dir: PathBuf,
    environment: BTreeMap<String, String>,
    timeout: Duration,
    tail_lines: usize,
    max_output_bytes: u64,
}

impl RequestKey {
    fn of(request: &CommandRequest<'_>) -> Self {
        Self {
            program: request.program.to_string(),
            args: request.args.to_vec(),
            current_dir: request.current_dir.to_path_buf(),
            environment: request.environment.clone(),
            timeout: request.timeout,
            tail_lines: request.tail_lines,
            max_output_bytes: request.max_output_bytes,
        }
    }
}

/// Runs `request` once per process: a later identical request gets the
/// first outcome, without starting the command again. Only for probes whose
/// answer rqlens takes to be fixed while it runs, such as the toolchain's
/// version.
pub(crate) fn run_once(request: CommandRequest<'_>) -> CommandOutcome {
    static SEEN: OnceLock<Mutex<BTreeMap<RequestKey, CommandOutcome>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Mutex::default);
    let key = RequestKey::of(&request);
    if let Some(outcome) = seen.lock().ok().and_then(|seen| seen.get(&key).cloned()) {
        return outcome;
    }
    let outcome = run(request);
    if let Ok(mut seen) = seen.lock() {
        seen.insert(key, outcome.clone());
    }
    outcome
}

/// A request together with what its command observes besides it: `inputs`,
/// the digest of the complete input fingerprint it runs on, and what
/// [`execute`] adds to the environment of every child.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ObservationKey {
    request: RequestKey,
    inputs: String,
    child: ChildContext,
}

impl ObservationKey {
    fn new(request: &CommandRequest<'_>, inputs: &str, child: &ChildContext) -> Self {
        Self {
            request: RequestKey::of(request),
            inputs: inputs.to_string(),
            child: child.clone(),
        }
    }
}

fn observations() -> &'static Mutex<BTreeMap<ObservationKey, CommandOutcome>> {
    static SHARED: OnceLock<Mutex<BTreeMap<ObservationKey, CommandOutcome>>> = OnceLock::new();
    SHARED.get_or_init(Mutex::default)
}

/// The observation of a command already run in this process under `key`
/// and offered with [`share_observation`], if any.
fn shared_observation(key: &ObservationKey) -> Option<CommandOutcome> {
    observations().lock().ok()?.get(key).cloned()
}

/// Offers `outcome` to later requests with the same `key`, once the inputs
/// are proved unchanged from before the command started until it ended. A
/// failed, timed-out or truncated outcome is offered as it is.
fn share_observation(key: ObservationKey, outcome: &CommandOutcome) {
    if let Ok(mut shared) = observations().lock() {
        shared.insert(key, outcome.clone());
    }
}

/// Where [`run_shared`] took its outcome from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    /// It started the command.
    Executed,
    /// An identical command an earlier caller in this process ran on the
    /// same inputs.
    Shared,
    /// The caller's fallback, such as a stored observation.
    Fallback,
}

/// An outcome of [`run_shared`] and where it came from.
pub(crate) struct Observed {
    pub(crate) outcome: CommandOutcome,
    pub(crate) source: Source,
}

/// Runs `request` between `check(before)` and `check(after)`, the checks
/// that the inputs `inputs` identifies are unchanged, where `checkpoints`
/// names the two. When an identical request (program, arguments, added
/// environment, working directory, timeout and output bounds) already ran in
/// this process on the same complete inputs, and the check after it passed,
/// its observation is returned as it is, failed or not, instead of starting
/// the command again; otherwise `fallback` may supply an outcome that stands
/// for the command's, which is never shared. Both checks still run, so the
/// inputs are proved unchanged from that execution until this use. Without
/// `inputs` (they are not completely known) nothing is shared.
pub(crate) fn run_shared(
    request: CommandRequest<'_>,
    inputs: Option<&str>,
    checkpoints: [&'static str; 2],
    check: impl Fn(&'static str) -> anyhow::Result<()>,
    fallback: impl FnOnce() -> Option<CommandOutcome>,
) -> anyhow::Result<Observed> {
    run_shared_as(
        request,
        &ChildContext::current(),
        inputs,
        checkpoints,
        check,
        fallback,
    )
}

/// [`run_shared`] for a child given `child`: the same context names the
/// observation and is what the command receives if it starts.
fn run_shared_as(
    request: CommandRequest<'_>,
    child: &ChildContext,
    inputs: Option<&str>,
    checkpoints: [&'static str; 2],
    check: impl Fn(&'static str) -> anyhow::Result<()>,
    fallback: impl FnOnce() -> Option<CommandOutcome>,
) -> anyhow::Result<Observed> {
    let [before, after] = checkpoints;
    check(before)?;
    let key = inputs.map(|inputs| ObservationKey::new(&request, inputs, child));
    let (outcome, source) = if let Some(outcome) = key.as_ref().and_then(shared_observation) {
        let mut reusing = crate::runs::phase("observation-reused");
        reusing.detail(outcome.command.join(" "));
        (outcome, Source::Shared)
    } else if let Some(outcome) = fallback() {
        (outcome, Source::Fallback)
    } else {
        (run_as(request, child), Source::Executed)
    };
    check(after)?;
    if let (Some(key), Source::Executed) = (key, source) {
        share_observation(key, &outcome);
    }
    Ok(Observed { outcome, source })
}

// For finite commands that cannot use partial output. Preserve native paths and
// environment values through Command rather than converting them to UTF-8.
pub(crate) fn checked_output(
    command: &mut Command,
    timeout: Duration,
) -> anyhow::Result<CommandOutcome> {
    let child = ChildContext::current();
    let outcome = execute(command, &child, timeout, DEFAULT_OUTPUT_LIMIT, 40);
    anyhow::ensure!(
        outcome.status == CommandStatus::Passed,
        "command {:?} {:?}: {}\n{}",
        outcome.command,
        outcome.status,
        outcome.reason.as_deref().unwrap_or("nonzero exit status"),
        outcome.stderr_tail
    );
    Ok(outcome)
}

/// The checked-out commit, when `root` is in a Git work tree.
pub(crate) fn git_revision(root: &Path) -> Option<String> {
    checked_output(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root),
        Duration::from_secs(10),
    )
    .ok()
    .map(|output| output.stdout.trim().to_string())
    .filter(|revision| !revision.is_empty())
}

/// Runs `command` and records it in run history.
fn execute(
    command: &mut Command,
    child: &ChildContext,
    timeout: Duration,
    limit: u64,
    tail_lines: usize,
) -> CommandOutcome {
    child.apply(command);
    let mut outcome = execute_unrecorded(command, timeout, limit, tail_lines);
    outcome.run = child.run.map(str::to_string);
    crate::runs::record_command(&outcome);
    outcome
}

fn execute_unrecorded(
    command: &mut Command,
    timeout: Duration,
    limit: u64,
    tail_lines: usize,
) -> CommandOutcome {
    let started = Instant::now();
    let mut outcome = CommandOutcome {
        started_at: crate::clock::now_rfc3339(),
        command: std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        working_directory: display_path(
            command.get_current_dir().unwrap_or_else(|| Path::new(".")),
        ),
        ..CommandOutcome::default()
    };
    let capture = match capture::Capture::new(command, limit) {
        Ok(capture) => capture,
        Err(error) => {
            outcome.reason = Some(format!("creating output capture: {error}"));
            outcome.duration_ms = started.elapsed().as_millis();
            return outcome;
        }
    };
    configure_process_group(command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            outcome.reason = Some(error.to_string());
            outcome.duration_ms = started.elapsed().as_millis();
            return outcome;
        }
    };
    let stop = wait_for_stop(&mut child, &capture, started, timeout, limit);
    // Also clean up descendants after a successful direct-child exit. Output is
    // disk-backed, so inherited handles can never block a reader waiting for EOF.
    terminate_process_tree(&mut child, matches!(stop, Stop::Exited));
    let status = reap(child);
    outcome.exit_code = status.as_ref().and_then(ExitStatus::code);
    (outcome.status, outcome.reason) = match stop {
        Stop::Exited if status.is_some_and(|status| status.success()) => {
            (CommandStatus::Passed, None)
        }
        Stop::Exited => (CommandStatus::Failed, None),
        Stop::TimedOut => (
            CommandStatus::TimedOut,
            Some(format!(
                "command exceeded {} milliseconds",
                timeout.as_millis()
            )),
        ),
        Stop::Failed(reason) => (CommandStatus::Failed, Some(reason)),
    };
    record_output(&mut outcome, &capture, tail_lines, limit);
    outcome.duration_ms = started.elapsed().as_millis();
    outcome
}

enum Stop {
    Exited,
    TimedOut,
    Failed(String),
}

fn wait_for_stop(
    child: &mut Child,
    capture: &capture::Capture,
    started: Instant,
    timeout: Duration,
    limit: u64,
) -> Stop {
    let mut exit = exit::ExitWatch::new(child);
    loop {
        match has_exited(child) {
            Ok(true) => return Stop::Exited,
            Err(error) => return Stop::Failed(format!("waiting for command: {error}")),
            Ok(false) => {}
        }
        if started.elapsed() >= timeout {
            return Stop::TimedOut;
        }
        match capture.exceeds_limit() {
            Ok(false) => {}
            Ok(true) => return Stop::Failed(output_limit_reason(limit)),
            Err(error) => return Stop::Failed(format!("inspecting command output: {error}")),
        }
        exit.pause();
    }
}

fn output_limit_reason(limit: u64) -> String {
    format!("command exceeded output limit of {limit} bytes per stream")
}

fn record_output(
    outcome: &mut CommandOutcome,
    capture: &capture::Capture,
    tail_lines: usize,
    limit: u64,
) {
    match capture.read(tail_lines) {
        Ok((stdout, stderr)) => {
            outcome.stdout = stdout.text;
            outcome.stderr = stderr.text;
            outcome.stdout_tail = stdout.tail;
            outcome.stderr_tail = stderr.tail;
            outcome.stdout_truncated = stdout.truncated;
            outcome.stderr_truncated = stderr.truncated;
            if stdout.truncated || stderr.truncated {
                record_output_failure(outcome, output_limit_reason(limit));
            }
        }
        Err(error) => {
            record_output_failure(outcome, format!("reading command output: {error}"));
        }
    }
}

fn record_output_failure(outcome: &mut CommandOutcome, reason: String) {
    outcome.reason.get_or_insert(reason);
    if outcome.status != CommandStatus::TimedOut {
        outcome.status = CommandStatus::Failed;
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn has_exited(child: &mut Child) -> std::io::Result<bool> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let pid = Pid::from_raw(child.id() as i32)
        .ok_or_else(|| std::io::Error::other("invalid child PID"))?;
    // Reserve the PID until tree cleanup, avoiding a PID-reuse race between
    // observing the leader's exit and signalling its process group.
    waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map(|status| status.is_some())
    .map_err(Into::into)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
fn has_exited(child: &mut Child) -> std::io::Result<bool> {
    child.try_wait().map(|status| status.is_some())
}

fn reap(mut child: Child) -> Option<ExitStatus> {
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                // Reap eventually without making the caller's deadline depend on
                // an uninterruptible process or a failed termination attempt.
                thread::spawn(move || {
                    let _ = child.wait();
                });
                return None;
            }
        }
    }
}

#[cfg(unix)]
fn configure_process_group(process: &mut Command) {
    use std::os::unix::process::CommandExt;
    process.process_group(0);
}

#[cfg(not(unix))]
fn configure_process_group(_process: &mut Command) {}

fn terminate_process_tree(child: &mut Child, _exited: bool) {
    // On platforms without non-reaping wait, an exited child's PID may already
    // have been reused. Do not signal that PID; file capture remains bounded.
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
    if _exited {
        return;
    }
    #[cfg(unix)]
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        // No shell utility or PATH lookup is involved in timeout cleanup.
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    {
        // Best effort on Windows; disk-backed capture does not depend on tree
        // termination succeeding in order to return within the deadline.
        if let Ok(mut killer) = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            let deadline = Instant::now() + Duration::from_millis(250);
            while matches!(killer.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let _ = killer.kill();
            reap(killer);
        }
    }
    let _ = child.kill();
}

fn display_path(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path))
        .to_string_lossy()
        .into_owned()
}
