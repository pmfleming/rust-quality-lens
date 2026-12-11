use super::{CommandRequest, CommandStatus, run};
use std::path::Path;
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
