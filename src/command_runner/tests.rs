use super::{CommandRequest, CommandStatus, run};
use crate::config::LensConfig;
use crate::measurement::InputSnapshot;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
fn shell(script: &str, timeout: Duration, limit: u64) -> super::CommandOutcome {
    let args = vec!["-c".to_string(), script.to_string()];
    let mut request = CommandRequest::new("sh", &args, Path::new("."));
    request.timeout = timeout;
    request.max_output_bytes = limit;
    run(request)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
#[test]
fn successful_parent_descendants_are_cleaned_up() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let args = vec![
        "-c".to_string(),
        "(sleep 0.3; printf leaked > marker) & printf done".to_string(),
    ];
    let outcome = run(CommandRequest::new("sh", &args, root.path()));
    assert_eq!(outcome.status, CommandStatus::Passed);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!root.path().join("marker").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn noisy_commands_fail_with_bounded_output() {
    let started = Instant::now();
    let outcome = shell(
        "while :; do printf 'large-output-line\\n'; done",
        Duration::from_secs(3),
        4096,
    );
    assert_eq!(outcome.status, CommandStatus::Failed);
    assert!(outcome.stdout_truncated);
    assert!(!outcome.completed());
    assert!(outcome.stdout.len() <= 4096);
    assert!(
        outcome
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("output limit"))
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    // Finishing before observation must not bypass the same output limit.
    let outcome = shell(
        "printf 1234567890; printf abcdefghij >&2",
        Duration::from_secs(3),
        4,
    );
    assert_eq!(outcome.status, CommandStatus::Failed);
    assert!(outcome.stdout_truncated && outcome.stderr_truncated);
    assert_eq!(outcome.stdout, "1234");
    assert_eq!(outcome.stderr, "abcd");
    assert_eq!(outcome.stdout_tail, "7890");
    assert_eq!(outcome.stderr_tail, "ghij");
}

#[test]
fn timeout_terminates_descendants_holding_output_handles() {
    let (program, arguments) = if cfg!(windows) {
        ("cmd", ["/C", "ping -n 30 127.0.0.1"])
    } else {
        ("sh", ["-c", "sleep 30 & wait"])
    };
    let args = arguments.map(str::to_string);
    let mut request = CommandRequest::new(program, &args, Path::new("."));
    request.timeout = Duration::from_millis(100);
    let started = Instant::now();
    assert_eq!(run(request).status, CommandStatus::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[cfg(unix)]
#[test]
fn an_identical_request_is_answered_without_running_again() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let script = ["-c".to_string(), "echo ran >> runs; cat runs".to_string()];
    let first = super::run_once(CommandRequest::new("sh", &script, root.path()));
    let second = super::run_once(CommandRequest::new("sh", &script, root.path()));
    assert_eq!(
        (first.stdout.as_str(), second.stdout.as_str()),
        ("ran\n", "ran\n")
    );
    let mut longer = CommandRequest::new("sh", &script, root.path());
    longer.timeout *= 2;
    assert_eq!(
        super::run_once(longer).stdout,
        "ran\nran\n",
        "another timeout runs again"
    );
    Ok(())
}

/// A project and a failing command that counts how often it started.
#[cfg(unix)]
struct Counted {
    root: tempfile::TempDir,
    _log: tempfile::TempDir,
    runs: PathBuf,
    config: LensConfig,
    script: [String; 2],
}

#[cfg(unix)]
impl Counted {
    const CHECKS: [&'static str; 2] = ["before", "after"];

    fn new() -> anyhow::Result<Self> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::write(root.path().join("src/lib.rs"), "pub fn before() {}")?;
        fs::write(
            root.path().join("rqlens.toml"),
            "source_roots = [\"src\"]\n",
        )?;
        let config = LensConfig::load(Some(root.path().join("rqlens.toml")))?;
        let log = tempfile::tempdir()?;
        let runs = log.path().join("runs");
        let script = format!("echo ran >> '{}'; exit 3", runs.display());
        Ok(Self {
            root,
            _log: log,
            runs,
            config,
            script: ["-c".to_string(), script],
        })
    }

    fn request(&self) -> super::CommandRequest<'_> {
        super::CommandRequest::new("sh", &self.script, self.root.path())
    }

    fn run(&self, snapshot: &InputSnapshot) -> anyhow::Result<super::CommandOutcome> {
        self.run_as(self.request(), &super::ChildContext::default(), snapshot)
    }

    /// Runs `request` for a child given `child`. Tests name the context
    /// rather than read the process's: other tests in this process write
    /// evidence stores, and a child started while one is written is told so.
    fn run_as(
        &self,
        request: super::CommandRequest<'_>,
        child: &super::ChildContext,
        snapshot: &InputSnapshot,
    ) -> anyhow::Result<super::CommandOutcome> {
        let check = |checkpoint| snapshot.ensure_unchanged(&self.config, checkpoint);
        super::run_shared_as(
            request,
            child,
            snapshot.complete_digest(),
            Self::CHECKS,
            check,
            || None,
        )
        .map(|observed| observed.outcome)
    }

    fn started(&self) -> anyhow::Result<usize> {
        Ok(fs::read_to_string(&self.runs)?.lines().count())
    }
}

#[cfg(unix)]
#[test]
fn identical_requests_on_unchanged_inputs_share_one_observation() -> anyhow::Result<()> {
    let counted = Counted::new()?;
    let snapshot = InputSnapshot::capture(&counted.config);
    assert_eq!(snapshot.fingerprint["complete"], true);
    let first = counted.run(&snapshot)?;
    let later = InputSnapshot::capture(&counted.config);
    let second = counted.run(&later)?;
    assert_eq!(
        counted.started()?,
        1,
        "a later run on the same inputs shares it"
    );
    assert_eq!(first.status, super::CommandStatus::Failed);
    assert_eq!(
        (second.status, second.exit_code, second.duration_ms),
        (first.status, first.exit_code, first.duration_ms),
        "the failure is shared as it is"
    );
    let mut longer = counted.request();
    longer.timeout *= 2;
    counted.run_as(longer, &super::ChildContext::default(), &later)?;
    assert_eq!(counted.started()?, 2, "another timeout runs again");
    let writing = super::ChildContext {
        store: Some(counted.root.path().join("lens.db")),
        run: None,
    };
    counted.run_as(counted.request(), &writing, &later)?;
    assert_eq!(
        counted.started()?,
        3,
        "a child told of a store write runs again"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn changed_inputs_stop_a_shared_command_and_need_a_new_observation() -> anyhow::Result<()> {
    let counted = Counted::new()?;
    let snapshot = InputSnapshot::capture(&counted.config);
    counted.run(&snapshot)?;
    let source = counted.root.path().join("src/lib.rs");
    crate::util::write_preserving_mtime(&source, "pub fn after_() {}")?;
    assert!(counted.run(&snapshot).is_err());
    assert_eq!(counted.started()?, 1, "stopped before it starts");
    counted.run(&InputSnapshot::capture(&counted.config))?;
    assert_eq!(counted.started()?, 2, "new inputs need a new observation");
    Ok(())
}
