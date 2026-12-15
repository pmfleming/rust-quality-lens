//! Where `correctness-run` takes its test observation from: a passed
//! coverage run of the same measurement, labelled instrumented, unless the
//! flag, a failed coverage run or a plain run later in the run says otherwise.
#![cfg(unix)]
#[path = "support/fake.rs"]
pub mod fake;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Result;
use fake::{Faked, NO_TRIGGER};
use project::Project;
use serde_json::Value;
use std::path::PathBuf;

const SOURCE: &str = "pub fn value() -> u8 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::value(), 1);\n    }\n}\n";
const LIBTEST: &str = "\nrunning 1 test\ntest tests::adds ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n";

/// A fixture with one unit test, its libtest output and a coverage export
/// for its source, written beside it.
struct Fixture {
    project: Project,
    scratch: tempfile::TempDir,
    history: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Result<Self> {
        let project = Project::library(name, SOURCE)?;
        let scratch = tempfile::tempdir()?;
        std::fs::write(scratch.path().join("libtest.txt"), LIBTEST)?;
        let summary = serde_json::json!({"count": 2, "covered": 2, "percent": 100.0});
        let summary = serde_json::json!({"lines": summary, "regions": summary,
            "functions": summary, "branches": {"count": 0, "covered": 0}});
        let file = project.path().canonicalize()?.join("src/lib.rs");
        let export = serde_json::json!({"data": [{"totals": summary, "files": [
            {"filename": file, "segments": [], "summary": summary}]}]});
        std::fs::write(scratch.path().join("export.json"), export.to_string())?;
        let history = scratch.path().join("history/runs.db");
        std::fs::create_dir_all(history.parent().unwrap_or(scratch.path()))?;
        Ok(Self {
            project,
            scratch,
            history,
        })
    }

    fn file(&self, name: &str) -> String {
        self.scratch
            .path()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    /// `rqlens <args>` with the fake toolchain printing the fixture's test
    /// output, plus `environment`.
    fn run(&self, args: &[&str], environment: &[(&str, &str)]) -> Result<Faked> {
        let tests = self.file("libtest.txt");
        let mut all = vec![("FAKE_TESTS", tests.as_str())];
        all.extend_from_slice(environment);
        fake::faked(&self.project, &self.history, args, NO_TRIGGER, &all)
    }

    /// The single row `sql` returns from the evidence store.
    fn row(&self, sql: &str) -> Result<Value> {
        self.project.row(sql)
    }
}

#[test]
fn correctness_run_takes_its_statuses_from_a_passed_coverage_run() -> Result<()> {
    let fixture = Fixture::new("from-coverage")?;
    let export = fixture.file("export.json");
    let coverage = [("FAKE_COVERAGE", export.as_str())];
    let measured = fixture.run(&["measure", "coverage", "correctness-run"], &coverage)?;
    measured.succeeded()?;
    assert_eq!(measured.test_runs(), 0, "{:?}", measured.calls);
    assert!(
        measured.stdout().contains(
            "correctness-run: complete; tests: instrumented build of this run's coverage run, \
             doc-tests not observed"
        ),
        "{}",
        measured.stdout()
    );
    let case = fixture.row("SELECT last_status, test_build FROM test_case")?;
    assert_eq!(
        case,
        serde_json::json!({"last_status": "passed", "test_build": "instrumented"})
    );
    let run = fixture.row(
        "SELECT run_status, test_build, observation, doc_tests_observed FROM test_run \
         WHERE tool = 'correctness-run'",
    )?;
    assert_eq!(
        run,
        serde_json::json!({"run_status": "passed", "test_build": "instrumented",
            "observation": "shared", "doc_tests_observed": 0})
    );

    // The flag, a failed coverage run and practices later in the same run
    // each make correctness-run execute the plain suite.
    for (args, environment) in [
        (
            vec![
                "measure",
                "coverage",
                "correctness-run",
                "--no-coverage-tests",
            ],
            coverage.to_vec(),
        ),
        (
            vec!["measure", "coverage", "correctness-run"],
            vec![("FAKE_COVERAGE", "fail")],
        ),
        (
            vec!["measure", "coverage", "correctness-run", "practices"],
            coverage.to_vec(),
        ),
    ] {
        let measured = fixture.run(&args, &environment)?;
        measured.succeeded()?;
        assert_eq!(measured.test_runs(), 1, "{args:?}: {:?}", measured.calls);
        let run = fixture
            .row("SELECT test_build, observation FROM test_run WHERE tool = 'correctness-run'")?;
        assert_eq!(
            run,
            serde_json::json!({"test_build": "plain", "observation": "executed"}),
            "{args:?}"
        );
    }
    Ok(())
}
