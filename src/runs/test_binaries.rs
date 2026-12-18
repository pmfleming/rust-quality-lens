//! How long each test binary of a `cargo test` or `cargo llvm-cov` run
//! took, from what Cargo and libtest print.
//!
//! Before it starts a test binary Cargo writes `Running <source>
//! (<executable>)` to standard error (`Running unittests <source> (…)` for a
//! library's or binary's own tests), and once it has run every one of them,
//! `Doc-tests <crate>` before each crate's doc-tests. libtest writes one
//! `test result: … finished in <seconds>s` line per binary to standard
//! output; a doc-test run writes one or more. The two streams are captured
//! apart, so the k-th `Running` header is paired with the k-th result line,
//! and only when that pairing is unambiguous ([`pair`]); doc-tests are not
//! recorded. Stable libtest prints no time per test, so none is recorded.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

use super::store::{Parent, Record};
use crate::command_runner::CommandOutcome;

/// One test binary a recorded command ran.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunTestBinary {
    pub(crate) run_id: String,
    /// The `run_command` that ran it.
    pub(crate) command_ordinal: i64,
    /// Its place among the command's test binaries, from 1.
    pub(crate) position: i64,
    /// `plain` (`cargo test`) or `instrumented` (`cargo llvm-cov`).
    pub(crate) build: String,
    /// The Cargo target: the executable's name without its hash, such as
    /// `scratchpad` or `tab_tests`.
    pub(crate) target: String,
    /// `unittests` for the tests of a library or binary target, `tests` for
    /// any other test target (integration tests, benches, examples).
    pub(crate) kind: String,
    /// The target's source file as Cargo printed it, such as `src/lib.rs`
    /// or `tests/tab_tests.rs`; empty when Cargo printed none.
    pub(crate) source: Option<String>,
    /// `ok` or `FAILED`, from libtest.
    pub(crate) result: String,
    pub(crate) passed: i64,
    pub(crate) failed: i64,
    pub(crate) ignored: i64,
    /// The binary's wall time as libtest measured it.
    pub(crate) duration_ms: i64,
}

impl Record for RunTestBinary {
    const NAME: &'static str = "run_test_binary";
    const KEY: &'static [&'static str] = &["run_id", "command_ordinal", "position"];
    const PARENTS: &'static [Parent] = &[Parent {
        columns: &["run_id", "command_ordinal"],
        table: "run_command",
        references: &["run_id", "ordinal"],
    }];
}

/// A `Running` header of Cargo's.
struct Header {
    kind: &'static str,
    source: Option<String>,
    target: String,
}

/// A `test result:` line of libtest's.
struct Outcome {
    result: String,
    counts: [i64; 3],
    duration_ms: i64,
}

static RUNNING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*Running (unittests )?(?:(.+?) )?\((.+)\)\s*$").ok());
static RUNNING_BARE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*Running (\S+)\s*$").ok());
static DOC_TESTS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*Doc-tests \S+\s*$").ok());
static RESULT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; \d+ filtered out; finished in ([0-9.]+)s",
    )
    .ok()
});
/// A doc-test's status line, such as `test src/lib.rs - f (line 3) ... ok`.
static DOC_TEST_STATUS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^test .+ - .*\(line \d+\)").ok());

/// The test binaries `outcome` ran, when it is a `cargo test` or `cargo
/// llvm-cov` run whose output pairs them with their results; keyed when
/// written.
pub(super) fn of(outcome: &CommandOutcome) -> Vec<RunTestBinary> {
    let program = outcome.command.first().map(String::as_str).unwrap_or("");
    let program = std::path::Path::new(program).file_stem();
    let build = match outcome.command.get(1).map(String::as_str) {
        Some("test") => "plain",
        Some("llvm-cov") => "instrumented",
        _ => return Vec::new(),
    };
    if program.is_none_or(|program| program != "cargo")
        || outcome.stdout_truncated
        || outcome.stderr_truncated
    {
        return Vec::new();
    }
    let rows = pair(&outcome.stderr, &outcome.stdout).unwrap_or_default();
    let rows = rows
        .into_iter()
        .zip(1..)
        .map(|((header, outcome), position)| {
            let [passed, failed, ignored] = outcome.counts;
            RunTestBinary {
                position,
                build: build.into(),
                target: header.target,
                kind: header.kind.into(),
                source: header.source,
                result: outcome.result,
                passed,
                failed,
                ignored,
                duration_ms: outcome.duration_ms,
                ..RunTestBinary::default()
            }
        });
    rows.collect()
}

/// Each `Running` header of `stderr` with its result line in `stdout`, in
/// order; `None` unless every header has one. Cargo runs every test binary
/// before any doc-test, so the first results are the binaries'. A binary
/// that printed no result line (it crashed, or has no libtest harness)
/// would shift every later pairing, so the pairing is refused when there
/// are fewer results than headers, more without doc-tests, fewer left over
/// than doc-test runs, or a doc-test status among the binaries' results.
fn pair(stderr: &str, stdout: &str) -> Option<Vec<(Header, Outcome)>> {
    let headers = stderr.lines().filter_map(header).collect::<Vec<_>>();
    let doc_tests = DOC_TESTS.as_ref()?;
    let doc_runs = stderr.lines().filter(|line| doc_tests.is_match(line));
    let doc_runs = doc_runs.count();
    let (outcomes, doc_test_block) = results(stdout)?;
    let left = outcomes.len().checked_sub(headers.len())?;
    let consistent = if doc_runs == 0 {
        left == 0
    } else {
        left >= doc_runs && doc_test_block.is_none_or(|block| block >= headers.len())
    };
    consistent.then(|| headers.into_iter().zip(outcomes).collect())
}

/// The `test result:` lines of `stdout` in order, and the index of the first
/// result whose block holds a doc-test status line, if any.
fn results(stdout: &str) -> Option<(Vec<Outcome>, Option<usize>)> {
    let (result, doc_test) = (RESULT.as_ref()?, DOC_TEST_STATUS.as_ref()?);
    let mut outcomes = Vec::new();
    let mut doc_test_block = None;
    for line in stdout.lines().map(str::trim) {
        if doc_test.is_match(line) {
            doc_test_block.get_or_insert(outcomes.len());
        }
        let Some(found) = result.captures(line) else {
            continue;
        };
        let count = |index: usize| found[index].parse::<i64>().unwrap_or_default();
        let seconds = found[5].parse::<f64>().unwrap_or_default();
        outcomes.push(Outcome {
            result: found[1].to_string(),
            counts: [count(2), count(3), count(4)],
            duration_ms: (seconds * 1000.0).round() as i64,
        });
    }
    Some((outcomes, doc_test_block))
}

/// The `Running` header `line` is, if it is one.
fn header(line: &str) -> Option<Header> {
    if let Some(found) = RUNNING.as_ref()?.captures(line) {
        return Some(Header {
            kind: if found.get(1).is_some() {
                "unittests"
            } else {
                "tests"
            },
            source: found
                .get(2)
                .map(|source| source.as_str().replace('\\', "/")),
            target: target_name(&found[3]),
        });
    }
    let found = RUNNING_BARE.as_ref()?.captures(line)?;
    Some(Header {
        kind: "tests",
        source: None,
        target: target_name(&found[1]),
    })
}

/// The target an executable such as `target/debug/deps/tab_tests-d696598d`
/// was built for: its file name without the extension and Cargo's hash.
fn target_name(executable: &str) -> String {
    let path = std::path::Path::new(executable.trim());
    let stem = path.file_stem().map_or_else(
        || executable.to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    match stem.rsplit_once('-') {
        Some((name, hash)) if !hash.is_empty() && hash.chars().all(|c| c.is_ascii_hexdigit()) => {
            name.to_string()
        }
        _ => stem,
    }
}

#[cfg(test)]
mod tests {
    use super::{RunTestBinary, of};
    use crate::command_runner::CommandOutcome;

    const STDERR: &str = "   Compiling app v0.1.0\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.20s\n     Running unittests src/lib.rs (target/debug/deps/app-3a134e5cfde36265)\n     Running tests/tab_tests.rs (target/debug/build/app/d696598df41c73de/out/tab_tests-d696598df41c73de)\n   Doc-tests app\n";
    const STDOUT: &str = "\nrunning 2 tests\ntest a ... ok\ntest b ... ok\n\ntest result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 156.81s\n\n\nrunning 1 test\ntest c ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s\n\n\nrunning 2 tests\ntest src/lib.rs - f (line 3) ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n\nrunning 1 test\ntest src/lib.rs - g (line 9) - compile fail ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s\n\nall doctests ran in 1.72s; merged doctests compilation took 1.56s\n";

    fn outcome(arguments: &[&str], stderr: &str, stdout: &str) -> CommandOutcome {
        let program = std::iter::once("/nix/store/x/bin/cargo");
        let command = program.chain(arguments.iter().copied()).map(String::from);
        CommandOutcome {
            command: command.collect(),
            stdout: stdout.into(),
            stderr: stderr.into(),
            ..CommandOutcome::default()
        }
    }

    /// Each `Running` binary gets its own result line and time, the
    /// doc-tests after them, merged or not, are left out, and the build is
    /// named by the command.
    #[test]
    fn binaries_are_paired_with_their_results_in_order() {
        let found = of(&outcome(&["test", "--workspace"], STDERR, STDOUT));
        let row = |position, target: &str, kind: &str, source: &str, result: &str| RunTestBinary {
            position,
            build: "plain".into(),
            target: target.into(),
            kind: kind.into(),
            source: Some(source.into()),
            result: result.into(),
            ..RunTestBinary::default()
        };
        let lib = RunTestBinary {
            passed: 2,
            ignored: 1,
            duration_ms: 156_810,
            ..row(1, "app", "unittests", "src/lib.rs", "ok")
        };
        let tabs = RunTestBinary {
            failed: 1,
            duration_ms: 50,
            ..row(2, "tab_tests", "tests", "tests/tab_tests.rs", "FAILED")
        };
        assert_eq!(found, [lib, tabs]);
        let covered = of(&outcome(&["llvm-cov", "--json"], STDERR, STDOUT));
        assert!(covered.iter().all(|row| row.build == "instrumented"));
        assert_eq!(covered.len(), 2);
    }

    /// No pairing is guessed: a binary without a result line, a doc-test
    /// result among the binaries', other commands and truncated output give
    /// no rows.
    #[test]
    fn ambiguous_output_records_nothing() {
        let without_doc_tests = STDERR.replace("   Doc-tests app\n", "");
        let one_result = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        let doc_test_first =
            format!("test src/lib.rs - f (line 3) ... ok\n{one_result}{one_result}{one_result}");
        for (arguments, stderr, stdout) in [
            (vec!["test"], STDERR, one_result.to_string()),
            (vec!["test"], without_doc_tests.as_str(), STDOUT.to_string()),
            (vec!["test"], STDERR, doc_test_first),
            (vec!["build"], STDERR, STDOUT.to_string()),
        ] {
            let found = of(&outcome(&arguments, stderr, &stdout));
            assert!(found.is_empty(), "{arguments:?} {stdout}");
        }
        let mut truncated = outcome(&["test"], STDERR, STDOUT);
        truncated.stderr_truncated = true;
        assert!(of(&truncated).is_empty());
    }
}
