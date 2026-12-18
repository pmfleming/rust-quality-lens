//! Where `correctness-run` and practices take their test observation from:
//! a passed coverage run of the same measurement (labelled instrumented),
//! and a passed run an earlier command observed on the same inputs (shown
//! with its original time and run, never a failed one).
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
        fake::coverage_export(&project, &scratch.path().join("export.json"), 2, true)?;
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

/// The practices test check's observation columns.
fn practice_observation(fixture: &Fixture) -> Result<Value> {
    fixture.row(
        "SELECT observation, observed_at, observed_run FROM practice_check \
         WHERE rule_id = 'rust.official.tests'",
    )
}

fn verify(fixture: &Fixture, args: &[&str], environment: &[(&str, &str)]) -> Result<Faked> {
    let mut all = vec!["verify"];
    all.extend_from_slice(args);
    fixture.run(&all, environment)
}

#[test]
fn a_passed_test_run_stands_for_the_next_command_on_the_same_inputs() -> Result<()> {
    let fixture = Fixture::new("stored-observation")?;
    let project = &fixture.project;
    project.write(".gitignore", "target/\n")?;
    project.git(&["init", "-q"])?;
    let first = verify(&fixture, &[], &[])?;
    first.succeeded()?;
    assert_eq!(first.test_runs(), 1);
    let executed = practice_observation(&fixture)?;
    assert_eq!(executed["observation"], "executed");
    assert!(executed["observed_run"].is_string(), "{executed}");

    // Nothing changed: the observation stands, with its time and run.
    assert_reused(&fixture, &executed)?;

    // Each of these executes the tests again; a changed argument vector is
    // covered by the key's unit test.
    for case in ["forced", "source edit", "fixture edit", "toolchain"] {
        assert_executes_again(&fixture, case)?;
    }
    Ok(())
}

/// A second `verify` and a `measure correctness-run` use the observation
/// `executed` describes, with its time and run, and execute nothing. The
/// second `verify` has another temporary directory, as every
/// `nix develop --command` does.
fn assert_reused(fixture: &Fixture, executed: &Value) -> Result<()> {
    let temporary = fixture.scratch.path().to_string_lossy().into_owned();
    let temporary = [
        ("TMPDIR", temporary.as_str()),
        ("NIX_BUILD_TOP", temporary.as_str()),
    ];
    let second = verify(fixture, &[], &temporary)?;
    second.succeeded()?;
    assert_eq!(second.test_runs(), 0, "{:?}", second.calls);
    let reused = practice_observation(fixture)?;
    assert_eq!(reused["observation"], "reused");
    assert_eq!(reused["observed_at"], executed["observed_at"]);
    assert_eq!(reused["observed_run"], executed["observed_run"]);
    let shown = format!(
        "tests: plain build, reused: observed {} in run {}, not executed now",
        executed["observed_at"].as_str().unwrap_or_default(),
        executed["observed_run"].as_str().unwrap_or_default()
    );
    assert!(second.stdout().contains(&shown), "{}", second.stdout());
    let phases = fake::history(
        &fixture.history,
        "SELECT tool FROM run_phase WHERE name = 'observation-stored'",
    )?;
    assert_eq!(phases, [serde_json::json!({"tool": "practices"})]);
    let measured = fixture.run(&["measure", "correctness-run"], &[])?;
    measured.succeeded()?;
    assert_eq!(measured.test_runs(), 0);
    let run = fixture.row(
        "SELECT test_build, observation, observed_at FROM test_run WHERE tool = 'correctness-run'",
    )?;
    assert_eq!(run["observation"], "reused");
    assert_eq!(run["test_build"], "plain");
    assert_eq!(run["observed_at"], executed["observed_at"]);
    Ok(())
}

/// After `case` the next `verify` executes the tests, and the one after it
/// does not.
fn assert_executes_again(fixture: &Fixture, case: &str) -> Result<()> {
    let mut args = Vec::new();
    let mut environment = Vec::new();
    match case {
        "forced" => args.push("--no-reuse"),
        "source edit" => {
            let source = SOURCE.replace("{ 1 }", "{ 1 + 0 }");
            fixture.project.write("src/lib.rs", &source)?;
        }
        "fixture edit" => {
            fixture
                .project
                .write("tests/data.txt", "read by a test\n")?;
        }
        _ => environment.push(("FAKE_CARGO_VERSION", "cargo 0.0.1 (fake)")),
    }
    let again = verify(fixture, &args, &environment)?;
    again.succeeded()?;
    assert_eq!(again.test_runs(), 1, "{case}: {:?}", again.calls);
    let unchanged = verify(fixture, &[], &environment)?;
    let repeated = unchanged.test_runs();
    assert_eq!(repeated, 0, "{case}, repeated: {:?}", unchanged.calls);
    Ok(())
}

#[test]
fn a_failed_test_run_is_never_reused_and_ends_an_earlier_pass() -> Result<()> {
    let fixture = Fixture::new("failed-observation")?;
    fixture.project.write(".gitignore", "target/\n")?;
    fixture.project.git(&["init", "-q"])?;
    verify(&fixture, &[], &[])?.succeeded()?;
    let failing = [("FAKE_TEST_EXIT", "101")];
    let failed = verify(&fixture, &["--no-reuse"], &failing)?;
    failed.succeeded()?;
    assert_eq!(failed.test_runs(), 1);
    for _ in 0..2 {
        let after = verify(&fixture, &[], &failing)?;
        assert_eq!(after.test_runs(), 1, "the failure is observed again");
        let check = fixture.row(
            "SELECT status, observation FROM practice_check WHERE rule_id = 'rust.official.tests'",
        )?;
        assert_eq!(
            check,
            serde_json::json!({"status": "failed", "observation": "executed"})
        );
    }
    assert!(
        fixture
            .project
            .query("SELECT key FROM test_observation")?
            .is_empty()
    );
    Ok(())
}

/// Coverage measured from other inputs counts nothing as covered: the
/// correctness review is partial and says why.
#[test]
fn stale_coverage_makes_the_correctness_review_partial() -> Result<()> {
    let fixture = Fixture::new("stale-coverage")?;
    let export = fixture.file("export.json");
    let coverage = [("FAKE_COVERAGE", export.as_str())];
    fixture
        .run(&["measure", "coverage"], &coverage)?
        .succeeded()?;
    let source = SOURCE.replace("{ 1 }", "{ 1 + 0 }");
    fixture.project.write("src/lib.rs", &source)?;
    fixture.run(&["measure", "correctness"], &[])?.succeeded()?;
    let gap = fixture
        .row("SELECT detail FROM artifact_gap WHERE tool = 'correctness' AND kind = 'stale'")?;
    assert_eq!(gap["detail"], "coverage.json input fingerprint is stale");
    let case = fixture.row("SELECT coverage_observed_modules FROM test_case")?;
    assert_eq!(case["coverage_observed_modules"], "");
    Ok(())
}

/// A coverage report that lists none of the test code after tests ran did not
/// read the test executables: coverage is partial and says why, and is
/// complete from a report that read them.
#[test]
fn coverage_that_missed_the_test_executables_is_partial() -> Result<()> {
    let fixture = Fixture::new("unread-tests")?;
    let missed = fixture.file("missed.json");
    fake::coverage_export(&fixture.project, std::path::Path::new(&missed), 2, false)?;
    let complete = "SELECT complete FROM artifact WHERE tool = 'coverage'";
    fixture
        .run(
            &["measure", "coverage"],
            &[("FAKE_COVERAGE", missed.as_str())],
        )?
        .succeeded()?;
    assert_eq!(fixture.row(complete)?["complete"], 0);
    let gap = fixture
        .row("SELECT detail FROM artifact_gap WHERE tool = 'coverage' AND kind = 'unsupported'")?;
    let detail = gap["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("did not read the test executables"),
        "{detail}"
    );
    let export = fixture.file("export.json");
    fixture
        .run(
            &["measure", "coverage"],
            &[("FAKE_COVERAGE", export.as_str())],
        )?
        .succeeded()?;
    assert_eq!(fixture.row(complete)?["complete"], 1);
    Ok(())
}

/// cargo-mutants' outcomes, not its exit status, give the mutation check its
/// score; without cargo-mutants the check is unavailable, not passed.
#[test]
fn mutation_outcomes_decide_the_mutation_check() -> Result<()> {
    let fixture = Fixture::new("mutants")?;
    fixture
        .project
        .config("[verification]\nmutation = true\n")?;
    let mutant = |summary: &str| {
        serde_json::json!({"summary": summary, "scenario": {"Mutant": {"file": "src/lib.rs",
            "span": {"start": {"line": 1}}, "function": {"function_name": "value"}}}})
    };
    let outcomes = serde_json::json!({"total_mutants": 2, "outcomes": [
        {"scenario": "Baseline", "summary": "Success"},
        mutant("CaughtMutant"), mutant("MissedMutant")]});
    std::fs::write(
        fixture.scratch.path().join("outcomes.json"),
        outcomes.to_string(),
    )?;
    let outcomes = fixture.file("outcomes.json");
    let check = |environment: &[(&str, &str)]| -> Result<Value> {
        fixture
            .run(&["measure", "practices-slow"], environment)?
            .succeeded()?;
        fixture.row("SELECT status FROM practice_check WHERE rule_id = 'rust.tests.mutation'")
    };
    let missed = check(&[("FAKE_MUTANTS", &outcomes), ("FAKE_MUTANTS_EXIT", "2")])?;
    assert_eq!(missed["status"], "failed");
    let score = fixture.row(
        "SELECT value FROM practice_metric WHERE rule_id = 'rust.tests.mutation' \
         AND name = 'mutation_score_percent'",
    )?;
    assert_eq!(score["value"], 50.0);
    assert_eq!(check(&[])?["status"], "unavailable");
    Ok(())
}

/// A test without a status says why: one in code the target Cargo builds
/// for here does not compile (its own `cfg`, or a file only such code
/// declares) is not applicable on this host and no unknown; one in a path
/// package the workspace's test command does not select was not executed,
/// which makes the run's evidence partial and names the package.
#[test]
fn tests_without_a_status_say_why() -> Result<()> {
    let lib = "pub fn value() -> u8 { 1 }\n\n#[cfg(all(test, target_os = \"none\"))]\nmod hidden;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::value(), 1);\n    }\n\n    #[cfg(target_os = \"none\")]\n    #[test]\n    fn elsewhere() {}\n}\n";
    let fixture = Fixture::new("unobserved")?;
    let project = &fixture.project;
    project
        .write(
            "Cargo.toml",
            "[package]\nname = 'unobserved'\nversion = '0.0.0'\nedition = '2024'\n\n[dependencies]\ndep = { path = 'crates/dep' }\n",
        )?
        .write("src/lib.rs", lib)?
        .write("src/hidden.rs", "#[test]\nfn hidden() {}\n")?
        .write(
            "crates/dep/Cargo.toml",
            "[package]\nname = 'dep'\nversion = '0.0.0'\nedition = '2024'\n",
        )?
        .write(
            "crates/dep/src/lib.rs",
            "pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {}\n}\n",
        )?
        .write(
            "rqlens.toml",
            "source_roots = ['src', 'crates']\n[rust]\nidentity_resolution = 'disabled'\n[verification]\nworkspace = true\n",
        )?;
    fixture
        .run(&["measure", "correctness-run"], &[])?
        .succeeded()?;
    let cases = project.query(
        "SELECT qualified_name, last_status, status_reason, test_build FROM test_case ORDER BY qualified_name",
    )?;
    // `elsewhere` is in `mod tests`, so its condition includes `test`.
    let hidden = "not compiled for this host: cfg(all(test, target_os = \"none\"))";
    let expected = serde_json::json!([
        {"qualified_name": "hidden", "last_status": "not_applicable",
         "status_reason": hidden, "test_build": null},
        {"qualified_name": "tests::adds", "last_status": "passed", "status_reason": null, "test_build": "plain"},
        {"qualified_name": "tests::elsewhere", "last_status": "not_applicable",
         "status_reason": hidden, "test_build": null},
        {"qualified_name": "tests::one", "last_status": "not_covered",
         "status_reason": "package not covered by `cargo test --workspace --all-targets`", "test_build": null},
    ]);
    assert_eq!(Value::Array(cases), expected);
    let run = fixture.row(
        "SELECT unknown, not_applicable, not_covered FROM test_run WHERE tool = 'correctness-run'",
    )?;
    assert_eq!(
        run,
        serde_json::json!({"unknown": 0, "not_applicable": 2, "not_covered": 1})
    );
    let gap = fixture.row(
        "SELECT kind, detail FROM artifact_gap WHERE tool = 'correctness-run' AND detail LIKE '%not executed%'",
    )?;
    let detail = gap["detail"].as_str().unwrap_or_default();
    assert!(
        gap["kind"] == "missing" && detail.contains("does not select their packages, dep (1)"),
        "{gap}"
    );
    let checked = fixture.run(&["check", "--fail-on", "test-failure"], &[])?;
    // The policy refuses partial evidence, naming the gap, not failed tests.
    assert!(!checked.output.status.success());
    let report = checked.stdout();
    assert!(report.contains("1 tests were not executed"), "{report}");
    assert!(!report.contains("\"failed_tests\""), "{report}");
    Ok(())
}
