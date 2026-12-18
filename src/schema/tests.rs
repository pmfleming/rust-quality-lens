//! Test inventory and execution tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// One discovered test with its attribution and last observed status.
/// Module lists are comma-separated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestCase {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) layer: String,
    pub(crate) module: String,
    pub(crate) tested_modules: String,
    pub(crate) tested_module_ids: String,
    pub(crate) coverage_observed_modules: String,
    pub(crate) coverage_observed_module_ids: String,
    pub(crate) defining_package: String,
    pub(crate) defining_target: String,
    pub(crate) identity_backend: String,
    pub(crate) description: String,
    pub(crate) kind: String,
    /// `passed`, `failed`, `skipped` or `ignored` as observed; without an
    /// observed status `not_applicable` (in code the target Cargo builds for
    /// on this host does not compile), `not_covered` (in a package the test
    /// command does not select) or `unknown`.
    pub(crate) last_status: String,
    pub(crate) last_duration: Option<f64>,
    /// The build the status was observed in: `plain` (`cargo test`) or
    /// `instrumented` (the coverage run); null when it was not observed.
    pub(crate) test_build: Option<String>,
    /// Why a `not_applicable` or `not_covered` test has no status: the
    /// condition that excludes it, or the command that does not select its
    /// package; null otherwise.
    pub(crate) status_reason: Option<String>,
    pub(crate) command: String,
}

impl Table for TestCase {
    const NAME: &'static str = "test_case";
}

impl TestCase {
    pub(crate) fn module_list(&self, field: &str) -> Vec<&str> {
        let value = match field {
            "tested_modules" => &self.tested_modules,
            "tested_module_ids" => &self.tested_module_ids,
            _ => return Vec::new(),
        };
        value
            .split(',')
            .filter(|module| !module.is_empty())
            .collect()
    }
}

/// Test counts per architectural layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestLayer {
    pub(crate) name: String,
    pub(crate) total: u64,
    pub(crate) passed: u64,
    pub(crate) failed: u64,
    pub(crate) skipped: u64,
    pub(crate) unknown: u64,
    pub(crate) not_applicable: u64,
    pub(crate) not_covered: u64,
    pub(crate) failed_ratio: f64,
}

impl Table for TestLayer {
    const NAME: &'static str = "test_layer";
}

/// Inventory totals and the test run outcome (null `run_status` when tests
/// were not executed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestRun {
    pub(crate) test_count: usize,
    pub(crate) integration_count: usize,
    pub(crate) inline_count: usize,
    pub(crate) benchmark_count: usize,
    pub(crate) example_count: usize,
    pub(crate) binary_count: usize,
    pub(crate) layer_count: usize,
    pub(crate) failed: usize,
    pub(crate) unknown: usize,
    /// Tests in code the target Cargo builds for on this host does not
    /// compile: not run here, and not unknown.
    pub(crate) not_applicable: usize,
    /// Tests in packages the test command does not select: not executed,
    /// which makes the evidence of a run partial.
    pub(crate) not_covered: usize,
    pub(crate) run_failed: bool,
    pub(crate) compile_failed: bool,
    pub(crate) run_status: Option<String>,
    pub(crate) run_duration: Option<f64>,
    pub(crate) stdout_tail: Option<String>,
    pub(crate) stderr_tail: Option<String>,
    pub(crate) coverage_module_count: usize,
    pub(crate) layer_ruleset: String,
    /// The build the tests ran in: `plain` (`cargo test`) or `instrumented`
    /// (the `cargo llvm-cov` run of coverage); null when not executed.
    pub(crate) test_build: Option<String>,
    /// How this tool came by the observation: `executed` (it started the
    /// tests), `shared` (another tool of the same run started them) or
    /// `reused` (an earlier command did; nothing was executed now).
    pub(crate) observation: Option<String>,
    /// When the observed execution started, and its run in run history.
    pub(crate) observed_at: Option<String>,
    pub(crate) observed_run: Option<String>,
    /// Whether doc-tests were part of the observed execution: only a plain
    /// `cargo test` without `--all-targets` runs them.
    pub(crate) doc_tests_observed: bool,
}

impl Table for TestRun {
    const NAME: &'static str = "test_run";
}

/// A passed, complete plain `cargo test` execution that a later command on
/// the same inputs may use instead of executing the tests again. Stored
/// under the pseudo-tool `test-observation`, at most one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestObservation {
    /// Digest of everything the execution depended on that rqlens can name
    /// (`facts::test_observation`).
    pub(crate) key: String,
    /// The command line, as a JSON array.
    pub(crate) command: String,
    pub(crate) working_directory: String,
    pub(crate) observed_at: String,
    pub(crate) observed_run: Option<String>,
    pub(crate) exit_code: i64,
    pub(crate) duration_ms: i64,
    pub(crate) stdout: String,
    pub(crate) stdout_tail: String,
    pub(crate) stderr_tail: String,
}

impl Table for TestObservation {
    const NAME: &'static str = "test_observation";
}
