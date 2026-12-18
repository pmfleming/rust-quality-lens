//! Whether cargo-llvm-cov's report read the test executables that ran.
//!
//! cargo-llvm-cov builds its report from the executables it finds in its
//! build directory, not from the ones Cargo ran. When it misses them, as
//! cargo-llvm-cov 0.8.5 does under Cargo's new build-directory layout (it
//! searches `deps/`, which that layout no longer has), the report holds
//! only the binaries Cargo copies to the profile directory and the code the
//! tests exercise reads as never run. A test executable contains its tests,
//! and the export lists every function of every executable it read (also of
//! files it leaves out of its file table, such as `tests/`). So a report
//! that read any test executable lists at least one function of test code:
//! an inline test (`#[test]` functions, `#[cfg(test)]` items, files only
//! test builds compile) or an integration test target. When tests ran, the
//! project has test code, and the report lists none of it, the report cannot
//! have covered the tests.
use serde_json::Value;
use std::collections::HashMap;

use crate::command_runner::CommandOutcome;
use crate::config::LensConfig;
use crate::facts::{CodeClass, FileFacts};
use crate::util::project_relative_path;

/// Why the report at `data` cannot have covered the tests the coverage run
/// `outcome` executed, or `None` when it lists test code, no test ran or
/// the project has no test code to look for. `layout` is the build
/// directory's layout ([`super::build::Build::layout`]), named in the
/// reason.
pub(super) fn unread_tests(
    config: &LensConfig,
    facts: &[FileFacts],
    data: &Value,
    outcome: &CommandOutcome,
    layout: &str,
) -> Option<String> {
    if !tests_ran(outcome) || !facts.iter().any(has_test_code) {
        return None;
    }
    let by_path = facts
        .iter()
        .map(|fact| {
            (
                project_relative_path(&config.project_root, &fact.path),
                fact,
            )
        })
        .collect::<HashMap<_, _>>();
    let functions = data["functions"].as_array().into_iter().flatten();
    let mut starts = functions.filter_map(|function| {
        let path = project_relative_path(&config.project_root, function["filenames"][0].as_str()?);
        Some((by_path.get(&path)?, function["regions"][0][0].as_u64()?))
    });
    if starts.any(|(fact, line)| is_test_code(fact, line as usize)) {
        return None;
    }
    Some(format!(
        "cargo llvm-cov's report lists no function of the project's test code although tests \
         ran: it did not read the test executables, so code they exercised reads as not run \
         (build directory layout: {layout})"
    ))
}

/// Whether the run's libtest output shows a test that passed or failed.
fn tests_ran(outcome: &CommandOutcome) -> bool {
    crate::facts::test_statuses(outcome)
        .iter()
        .any(|(name, test)| {
            name != "__run__" && matches!(test.status.as_str(), "passed" | "failed")
        })
}

fn has_test_code(fact: &FileFacts) -> bool {
    fact.target_kind == "test"
        || fact.code_class == CodeClass::InlineTests
        || !fact.test_only_spans.is_empty()
}

/// Whether `line` of the file `fact` is test code a test executable holds:
/// an integration test target's root, or an inline test.
fn is_test_code(fact: &FileFacts, line: usize) -> bool {
    fact.target_kind == "test" || fact.class_of_lines(line, line) == CodeClass::InlineTests
}

#[cfg(test)]
mod tests {
    use super::unread_tests;
    use crate::command_runner::{CommandOutcome, CommandStatus};
    use crate::config::LensConfig;
    use crate::facts::{FileFacts, LineSpan};
    use serde_json::{Value, json};
    use std::path::Path;

    const LIBTEST: &str = "running 1 test\ntest tests::adds ... ok\n\n\
        test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n";

    /// `/project/src/lib.rs` with an inline test module on lines 5 to 9.
    fn facts() -> Vec<FileFacts> {
        let mut library = FileFacts::test_fact("/project/src/lib.rs", "crate");
        library.test_only_spans = vec![LineSpan {
            start_line: 5,
            end_line: 9,
        }];
        vec![library]
    }

    /// An export listing a function of `/project/src/lib.rs` starting at
    /// each of `lines`.
    fn export(lines: &[u64]) -> Value {
        let functions = lines.iter().map(|line| {
            json!({"name": "f", "count": 1, "filenames": ["/project/src/lib.rs"],
                "regions": [[line, 1, line + 1, 2, 1, 0, 0, 0]]})
        });
        json!({"functions": functions.collect::<Vec<_>>()})
    }

    fn unread(facts: &[FileFacts], data: &Value, stdout: &str) -> Option<String> {
        let config = LensConfig::test_config("demo", Path::new("/project"));
        let outcome = CommandOutcome {
            status: CommandStatus::Passed,
            stdout: stdout.to_string(),
            ..CommandOutcome::default()
        };
        unread_tests(&config, facts, data, &outcome, "build-dir")
    }

    #[test]
    fn a_report_without_test_code_after_tests_ran_did_not_read_them() {
        let reason = unread(&facts(), &export(&[1]), LIBTEST);
        assert!(
            reason
                .as_deref()
                .is_some_and(|reason| reason.contains("layout: build-dir")),
            "{reason:?}"
        );
        assert!(
            unread(&facts(), &json!({}), LIBTEST).is_some(),
            "no functions"
        );
    }

    #[test]
    fn a_report_with_test_code_or_without_tests_to_read_is_complete() {
        assert_eq!(unread(&facts(), &export(&[1, 6]), LIBTEST), None);
        assert_eq!(unread(&facts(), &export(&[1]), ""), None, "no test ran");
        let mut project_only = facts();
        project_only[0].test_only_spans.clear();
        assert_eq!(unread(&project_only, &export(&[1]), LIBTEST), None);
        let mut integration = facts();
        integration[0].target_kind = "test".into();
        assert_eq!(unread(&integration, &export(&[1]), LIBTEST), None);
    }
}
