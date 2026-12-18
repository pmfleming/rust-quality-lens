//! `rqlens` with Cargo and Git replaced by scripts that log every Cargo call,
//! answer the expensive subcommands at once and hand everything else
//! (metadata, versions, helper builds) to the real programs, and with a
//! rust-analyzer that only knows its version. Each answers the calls named
//! in `$FAKE_SLOW` (`;`-separated, such as `git rev-parse HEAD`) 4 seconds
//! late, as a busy machine may.
use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use super::project::Project;

/// Stands in for Cargo. Writes `src/added.rs` when a call starts with
/// `$FAKE_TRIGGER`. `cargo test` prints `$FAKE_TESTS` (a file of libtest
/// output) and exits with `$FAKE_TEST_EXIT`; `cargo llvm-cov` with
/// `$FAKE_COVERAGE` set to a file (with or without `--no-clean`) copies it as
/// its export and prints `$FAKE_TESTS`, or fails when it is `fail`, and else
/// writes nothing.
/// `cargo mutants` copies `$FAKE_MUTANTS` as its outcomes and exits with
/// `$FAKE_MUTANTS_EXIT`, or is not installed when it is unset.
/// `cargo public-api` prints `$FAKE_PUBLIC_API` when it is set.
/// `cargo --version` answers `$FAKE_CARGO_VERSION` when it is set.
const FAKE_CARGO: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case ";$FAKE_SLOW;" in *";cargo $*;"*) sleep 4 ;; esac
if [ "$1 $2" = "llvm-cov --no-clean" ]; then shift 2; set -- llvm-cov "$@"; fi
case "$*" in
  "$FAKE_TRIGGER"*) printf 'pub fn added() {}\n' > "$FAKE_WRITE" ;;
esac
case "$1 $2" in
  "llvm-cov --version") echo "cargo-llvm-cov 0.0.0"; exit 0 ;;
  "llvm-cov --json")
    [ "$FAKE_COVERAGE" = fail ] && exit 101
    if [ -n "$FAKE_COVERAGE" ]; then
      cp "$FAKE_COVERAGE" "$4"
      [ -n "$FAKE_TESTS" ] && cat "$FAKE_TESTS"
    fi
    exit 0 ;;
esac
case "$1" in
  --version) [ -n "$FAKE_CARGO_VERSION" ] && { echo "$FAKE_CARGO_VERSION"; exit 0; } ;;
  test)
    case "$*" in *--doc*) exit 0 ;; esac
    [ -n "$FAKE_TESTS" ] && cat "$FAKE_TESTS"
    exit "${FAKE_TEST_EXIT:-0}" ;;
  fmt|check|clippy|doc|llvm-cov) exit 0 ;;
  public-api)
    [ -n "$FAKE_PUBLIC_API" ] && { cat "$FAKE_PUBLIC_API"; exit 0; } ;;
  mutants)
    [ -n "$FAKE_MUTANTS" ] || { echo "error: no such command: mutants" >&2; exit 101; }
    mkdir -p "$4/mutants.out" && cp "$FAKE_MUTANTS" "$4/mutants.out/outcomes.json"
    exit "${FAKE_MUTANTS_EXIT:-0}" ;;
esac
exec "$REAL_CARGO" "$@"
"#;

/// Stands in for Git the same way: writes `src/added.rs` when a call starts
/// with `$FAKE_GIT_TRIGGER`. A fingerprint asks Git after reading the files,
/// so a file written at its first Git call is missing from the snapshot.
const FAKE_GIT: &str = r#"#!/bin/sh
case "$*" in
  "$FAKE_GIT_TRIGGER"*) printf 'pub fn added() {}\n' > "$FAKE_WRITE" ;;
esac
case ";$FAKE_SLOW;" in *";git $*;"*) sleep 4 ;; esac
exec "$REAL_GIT" "$@"
"#;

/// Stands in for rust-analyzer: answers `--version` and fails to start as
/// a language server, so semantic identity is unavailable.
const FAKE_ANALYZER: &str = r#"#!/bin/sh
case ";$FAKE_SLOW;" in *";rust-analyzer $*;"*) sleep 4 ;; esac
[ "$*" = --version ] && { echo "rust-analyzer 0.0.0-fake"; exit 0; }
exit 1
"#;

/// A trigger no call starts with.
pub const NO_TRIGGER: &str = "(none)";

fn real(program: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").context("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|program| program.is_file())
        .with_context(|| format!("{program} on PATH"))
}

/// A faked run's output and the Cargo calls it made.
pub struct Faked {
    pub output: Output,
    pub calls: Vec<String>,
}

impl Faked {
    /// Executions of the plain test suite (`cargo test`, not doc-tests).
    pub fn test_runs(&self) -> usize {
        let plain = |call: &&String| call.starts_with("test ") && !call.contains("--doc");
        self.calls.iter().filter(plain).count()
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.output.stdout).into_owned()
    }

    /// Fails with stderr unless the run succeeded.
    pub fn succeeded(&self) -> Result<&Self> {
        anyhow::ensure!(
            self.output.status.success(),
            "{}",
            String::from_utf8_lossy(&self.output.stderr)
        );
        Ok(self)
    }
}

/// Writes the fake programs into `bin`.
fn install(bin: &Path) -> Result<()> {
    std::fs::create_dir_all(bin)?;
    for (name, script) in [
        ("cargo", FAKE_CARGO),
        ("git", FAKE_GIT),
        ("rust-analyzer", FAKE_ANALYZER),
    ] {
        let fake = bin.join(name);
        std::fs::write(&fake, script)?;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// `rqlens <args>` with Cargo, Git and rust-analyzer replaced, recording run
/// history in `history`. A file appears when a Cargo call starts with
/// `trigger`, or a Git call with what follows `git `. `environment` adds
/// variables, such as the `FAKE_*` ones above.
pub fn faked(
    project: &Project,
    history: &Path,
    args: &[&str],
    trigger: &str,
    environment: &[(&str, &str)],
) -> Result<Faked> {
    // One place per history, so that repeated runs see the same toolchain.
    let bin = history.with_file_name("bin");
    install(&bin)?;
    let (cargo_trigger, git_trigger) = match trigger.strip_prefix("git ") {
        Some(git) => (NO_TRIGGER, git),
        None => (trigger, NO_TRIGGER),
    };
    let log = bin.join("calls.log");
    std::fs::write(&log, "")?;
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    let mut command = project.command(args);
    command
        .env("PATH", path)
        .env("REAL_CARGO", real("cargo")?)
        .env("REAL_GIT", real("git")?)
        .env("FAKE_LOG", &log)
        .env("FAKE_TRIGGER", cargo_trigger)
        .env("FAKE_GIT_TRIGGER", git_trigger)
        .env("FAKE_WRITE", project.join("src/added.rs"))
        .env("RQLENS_RUNS_DB", history)
        .env_remove("CARGO_LLVM_COV");
    for name in [
        "FAKE_TESTS",
        "FAKE_TEST_EXIT",
        "FAKE_COVERAGE",
        "FAKE_CARGO_VERSION",
        "FAKE_MUTANTS",
        "FAKE_MUTANTS_EXIT",
        "FAKE_PUBLIC_API",
        "FAKE_SLOW",
    ] {
        command.env_remove(name);
    }
    command.envs(environment.iter().copied());
    let output = command.output()?;
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    Ok(Faked {
        output,
        calls: calls.lines().map(str::to_string).collect(),
    })
}

/// Rows of `sql` against the run history in `history`.
pub fn history(history: &Path, sql: &str) -> Result<Vec<serde_json::Value>> {
    let mut command = super::project::rqlens();
    command
        .env("RQLENS_RUNS_DB", history)
        .args(["runs", "query", sql]);
    let output = super::project::expect(&mut command, true)?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// Writes to `path` a cargo-llvm-cov export in which all `lines` lines of
/// the project's `src/lib.rs` are covered, for `$FAKE_COVERAGE`. With
/// `read_tests` it lists a function starting on every line of the file as
/// written now, as a report that read the test executables does; without,
/// it lists none, as a report that missed them.
pub fn coverage_export(project: &Project, path: &Path, lines: u64, read_tests: bool) -> Result<()> {
    let summary = serde_json::json!({"count": lines, "covered": lines, "percent": 100.0});
    let summary = serde_json::json!({"lines": summary, "regions": summary,
        "functions": summary, "branches": {"count": 0, "covered": 0}});
    let file = project.path().canonicalize()?.join("src/lib.rs");
    let written = if read_tests {
        project.read("src/lib.rs")?.lines().count()
    } else {
        0
    };
    let functions = (1..=written).map(|line| {
        serde_json::json!({"name": "f", "count": 1, "filenames": [file],
            "regions": [[line, 1, line, 2, 1, 0, 0, 0]]})
    });
    let export = serde_json::json!({"data": [{"totals": summary,
        "functions": functions.collect::<Vec<_>>(), "files": [
        {"filename": file, "segments": [], "summary": summary}]}]});
    Ok(std::fs::write(path, export.to_string())?)
}
