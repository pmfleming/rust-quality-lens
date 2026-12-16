//! The project's test suite as `practices` and `correctness-run` observe it:
//! the plain `cargo test`, executed by the tool, shared with an earlier tool
//! of the same process, taken from the instrumented coverage run of the same
//! run (`correctness-run` only), or reused from a passed observation an
//! earlier command stored on the same inputs (`docs/evidence-pipeline.md`).
use anyhow::Result;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::sync::{Mutex, OnceLock};

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, Source, run_shared};
use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::store::Transaction;

mod stored;

/// The build of `cargo test`.
pub(crate) const PLAIN: &str = "plain";
/// The build of the `cargo llvm-cov` run of coverage.
pub(crate) const INSTRUMENTED: &str = "instrumented";

/// Where a run may take test observations from besides executing the tests,
/// and the instrumented coverage run's outcome once coverage offers it.
#[derive(Default)]
pub(crate) struct TestSources {
    /// Reuse what earlier commands left: a stored observation, the
    /// coverage build (`--no-reuse` off).
    reuse_stored: bool,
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
    /// `executed` (by this tool), `shared` (with an earlier tool of this
    /// run) or `reused` (an earlier command's stored observation).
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
    /// Lets this run reuse stored observations (`reuse_stored`) and take
    /// `correctness-run`'s statuses from its coverage run (`from_coverage`).
    pub(crate) fn allow_test_sources(&mut self, reuse_stored: bool, from_coverage: bool) {
        self.tests.reuse_stored = reuse_stored;
        self.tests.from_coverage = from_coverage;
    }

    /// Whether this run may reuse what earlier commands left (`--no-reuse`
    /// off), such as the coverage build.
    pub(crate) fn reuse_allowed(&self) -> bool {
        self.tests.reuse_stored
    }

    /// How `tool` observed the tests in this run, if it did.
    pub(crate) fn test_note(&self, tool: &str) -> Option<String> {
        self.tests.notes.lock().ok()?.get(tool).cloned()
    }

    /// The key material of the plain test `request` on this run's inputs
    /// ([`stored::key_material`]); `None` when the sources or the toolchain
    /// are not completely known.
    fn test_key_material(&self, request: &CommandRequest) -> Option<String> {
        let snapshot = &self.snapshot;
        snapshot.toolchain.rustc_version.as_ref()?;
        snapshot.toolchain.cargo_version.as_ref()?;
        let toolchain = serde_json::to_value(&snapshot.toolchain).ok()?;
        let configuration = snapshot.fingerprint["config_digest"].as_str()?;
        let sources = snapshot.sources()?;
        Some(stored::key_material(
            request,
            sources,
            &toolchain,
            configuration,
        ))
    }

    /// Observes the configured `cargo test` for `tool`, between checks that
    /// the inputs still match the run's snapshot, named by `checkpoints`. In
    /// order of preference: the observation of an earlier tool of this
    /// process, a stored passed observation of an earlier command on the
    /// same inputs, with `instrumented` this run's coverage run, and else a
    /// new execution, which replaces the stored observation in `evidence`.
    pub(crate) fn observe_tests(
        &self,
        config: &LensConfig,
        evidence: &Transaction<'_>,
        tool: &str,
        checkpoints: [&'static str; 2],
        instrumented: bool,
    ) -> Result<Observation> {
        let arguments = config.verification.cargo_test_arguments();
        let request = CommandRequest::in_project(config, "cargo", &arguments);
        let material = self.test_key_material(&request);
        let project = stored::Project {
            root: &config.project_root,
            excluded: [config.output_dir.clone(), config.target_directory()],
        };
        let check = |checkpoint| self.snapshot.ensure_unchanged(config, checkpoint);
        let key = RefCell::new(None);
        let from_coverage = Cell::new(false);
        let fallback = || {
            *key.borrow_mut() = stored::Key::now(&project, material.as_deref());
            let found = self.stored_observation(evidence, key.borrow().as_ref());
            found.or_else(|| {
                let coverage = self.coverage_observation(instrumented)?;
                from_coverage.set(true);
                Some(coverage)
            })
        };
        let inputs = self.snapshot.complete_digest();
        let observed = run_shared(request, inputs, checkpoints, check, fallback)?;
        let outcome = observed.outcome;
        let observation = match observed.source {
            Source::Shared => Observation::of(outcome, PLAIN, "shared"),
            Source::Fallback if from_coverage.get() => {
                Observation::of(outcome, INSTRUMENTED, "shared")
            }
            Source::Fallback => Observation::of(outcome, PLAIN, "reused"),
            Source::Executed => {
                stored::replace(&project, evidence, key.into_inner(), &outcome)?;
                Observation::of(outcome, PLAIN, "executed")
            }
        };
        if let Ok(mut notes) = self.tests.notes.lock() {
            notes.insert(tool.to_string(), observation.note());
        }
        Ok(observation)
    }

    /// A passed observation an earlier command stored under `key`, unless
    /// reuse is off or the slow tier saw flaky tests.
    fn stored_observation(
        &self,
        evidence: &Transaction<'_>,
        key: Option<&stored::Key>,
    ) -> Option<CommandOutcome> {
        let reusable = self.tests.reuse_stored && !stored::flaky(evidence);
        let outcome = stored::find(evidence, key.filter(|_| reusable)?)?;
        let run = outcome.run.as_deref().unwrap_or("not recorded");
        let at = &outcome.started_at;
        crate::runs::phase("observation-stored").detail(format!("observed {at} in run {run}"));
        Some(outcome)
    }

    /// This run's coverage run, when `instrumented` and coverage offered it.
    fn coverage_observation(&self, instrumented: bool) -> Option<CommandOutcome> {
        let coverage = self.tests.instrumented.get().filter(|_| instrumented)?;
        crate::runs::phase("observation-from-coverage").detail(coverage.command.join(" "));
        Some(coverage.clone())
    }
}
