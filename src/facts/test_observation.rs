//! The project's test suite as `practices` and `correctness-run` observe it:
//! the plain `cargo test`, executed by the tool, shared with an earlier tool
//! of the same process, taken from the instrumented coverage run of the same
//! run (`correctness-run` only) (`docs/evidence-pipeline.md`).
use anyhow::Result;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, Source, run_shared};
use crate::config::LensConfig;
use crate::facts::RunContext;

/// The build of `cargo test`.
pub(crate) const PLAIN: &str = "plain";
/// The build of the `cargo llvm-cov` run of coverage.
pub(crate) const INSTRUMENTED: &str = "instrumented";

/// Where a run may take test observations from besides executing the tests,
/// and the instrumented coverage run's outcome once coverage offers it.
#[derive(Default)]
pub(crate) struct TestSources {
    /// Let `correctness-run` take its statuses from this run's coverage run
    /// (`--no-coverage-tests` off, and no plain run follows in this run).
    from_coverage: bool,
    instrumented: OnceLock<CommandOutcome>,
    /// Per tool, how it observed the tests, for its line in the output.
    notes: Mutex<std::collections::BTreeMap<String, String>>,
}

impl TestSources {
    /// Offers the coverage run's outcome to `correctness-run`: only a passed,
    /// complete run whose export was read, run between passing checks.
    pub(crate) fn offer_instrumented(&self, outcome: CommandOutcome) {
        if self.from_coverage && outcome.status == CommandStatus::Passed && outcome.completed() {
            let _ = self.instrumented.set(outcome);
        }
    }
}

/// One observation of the test suite and where it came from.
pub(crate) struct Observation {
    pub(crate) outcome: CommandOutcome,
    /// [`PLAIN`] or [`INSTRUMENTED`].
    pub(crate) build: &'static str,
    /// `executed` (by this tool) or `shared` (with an earlier tool of this
    /// run).
    pub(crate) origin: &'static str,
    /// When the observed execution started, and its run in run history.
    pub(crate) observed_at: String,
    pub(crate) run: Option<String>,
}

impl Observation {
    fn of(outcome: CommandOutcome, build: &'static str, origin: &'static str) -> Self {
        Self {
            observed_at: outcome.started_at.clone(),
            run: outcome.run.clone(),
            outcome,
            build,
            origin,
        }
    }

    /// Whether doc-tests were part of the execution: only a plain
    /// `cargo test` without `--all-targets` runs them.
    pub(crate) fn doc_tests_observed(&self, config: &LensConfig) -> bool {
        self.build == PLAIN && !config.verification.all_targets
    }

    /// `tests: <build> build, ...`: whether the tests were executed now,
    /// shared within this run, taken from its coverage run or reused from
    /// an earlier command.
    fn note(&self) -> String {
        let build = self.build;
        match self.origin {
            "reused" => format!(
                "tests: {build} build, reused: observed {} in run {}, not executed now",
                self.observed_at,
                self.run.as_deref().unwrap_or("not recorded")
            ),
            _ if build == INSTRUMENTED => {
                "tests: instrumented build of this run's coverage run, doc-tests not observed"
                    .into()
            }
            "shared" => format!("tests: {build} build, shared within this run"),
            _ => format!("tests: {build} build, executed"),
        }
    }

    /// The observation as practices records it with its test check.
    pub(crate) fn json(&self) -> Value {
        json!({"origin": self.origin, "build": self.build,
            "observed_at": self.observed_at, "run": self.run})
    }
}

impl RunContext {
    /// Lets this run take `correctness-run`'s statuses from its coverage
    /// run.
    pub(crate) fn allow_tests_from_coverage(&mut self, from_coverage: bool) {
        self.tests.from_coverage = from_coverage;
    }

    /// How `tool` observed the tests in this run, if it did.
    pub(crate) fn test_note(&self, tool: &str) -> Option<String> {
        self.tests.notes.lock().ok()?.get(tool).cloned()
    }

    /// Observes the configured `cargo test` for `tool`, between checks that
    /// the inputs still match the run's snapshot, named by `checkpoints`. In
    /// order of preference: the observation of an earlier tool of this
    /// process, with `instrumented` this run's coverage run, and else a new
    /// execution.
    pub(crate) fn observe_tests(
        &self,
        config: &LensConfig,
        tool: &str,
        checkpoints: [&'static str; 2],
        instrumented: bool,
    ) -> Result<Observation> {
        let arguments = config.verification.cargo_test_arguments();
        let request = CommandRequest::in_project(config, "cargo", &arguments);
        let check = |checkpoint| self.snapshot.ensure_unchanged(config, checkpoint);
        let fallback = || {
            let coverage = self.tests.instrumented.get().filter(|_| instrumented)?;
            crate::runs::phase("observation-from-coverage").detail(coverage.command.join(" "));
            Some(coverage.clone())
        };
        let inputs = self.snapshot.complete_digest();
        let observed = run_shared(request, inputs, checkpoints, check, fallback)?;
        let outcome = observed.outcome;
        let observation = match observed.source {
            Source::Shared => Observation::of(outcome, PLAIN, "shared"),
            Source::Fallback => Observation::of(outcome, INSTRUMENTED, "shared"),
            Source::Executed => Observation::of(outcome, PLAIN, "executed"),
        };
        if let Ok(mut notes) = self.tests.notes.lock() {
            notes.insert(tool.to_string(), observation.note());
        }
        Ok(observation)
    }
}
