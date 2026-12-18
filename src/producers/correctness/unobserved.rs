//! Why a test has no observed status.
//!
//! A test in code the target Cargo builds for on this host does not compile
//! (`#[cfg(windows)]` on Linux, or a file only such code declares) cannot
//! have one here: it is `not_applicable`, with the condition, and neither
//! failed nor unknown. A test of a package the configured test command does
//! not select (a path dependency outside the workspace, or a separate
//! package under the source roots) was not executed although it could be:
//! it is `not_covered`, with the command, and a run's evidence is partial
//! for it rather than failed, since nothing failed. The project acts by
//! adding the package to the workspace or leaving it out of the source
//! roots. Any other test without a status stays `unknown`.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::config::LensConfig;
use crate::facts::{FileFacts, TestFact};

pub(super) const NOT_APPLICABLE: &str = "not_applicable";
pub(super) const NOT_COVERED: &str = "not_covered";

/// What decides the status of a test that has none.
pub(super) struct Unobserved {
    /// Tests in code the target does not compile, by path and line, with
    /// the condition that excludes each.
    inactive: BTreeMap<(String, usize), String>,
    /// The packages the test command selects, by name; `None` when unknown.
    covered: Option<BTreeSet<String>>,
    command: String,
}

impl Unobserved {
    pub(super) fn of(config: &LensConfig, facts: &[FileFacts]) -> Self {
        let timeout = Duration::from_secs(config.verification.timeout_seconds);
        let command = config.verification.cargo_test_arguments();
        let command = command.iter().take_while(|argument| *argument != "--");
        let command = command.map(String::as_str).collect::<Vec<_>>();
        Self {
            inactive: crate::semantic::inactive_tests(config, facts, timeout),
            covered: covered_packages(config),
            command: format!("cargo {}", command.join(" ")),
        }
    }

    /// The status of `test`, of `package`, which has no observed status,
    /// and why it has none.
    pub(super) fn status(&self, test: &TestFact, package: &str) -> (&'static str, Option<String>) {
        if let Some(condition) = self.inactive.get(&(test.path.clone(), test.line)) {
            let reason = format!("not compiled for this host: cfg({condition})");
            return (NOT_APPLICABLE, Some(reason));
        }
        let covered = self.covered.as_ref();
        if covered.is_some_and(|covered| !covered.contains(package)) {
            let reason = format!("package not covered by `{}`", self.command);
            return (NOT_COVERED, Some(reason));
        }
        ("unknown", None)
    }

    /// The test command, as `cargo test …` without harness arguments.
    pub(super) fn command(&self) -> &str {
        &self.command
    }
}

/// The names of the packages the configured test command selects: with
/// `--workspace` every member of the project's workspace but the excluded
/// ones, otherwise its default members. `None` without the project's Cargo
/// metadata.
fn covered_packages(config: &LensConfig) -> Option<BTreeSet<String>> {
    let metadata = config.cargo_metadata.as_ref()?;
    let verification = &config.verification;
    let selected = if verification.workspace {
        &metadata["workspace_members"]
    } else {
        &metadata["workspace_default_members"]
    };
    let ids = selected.as_array()?.iter().filter_map(Value::as_str);
    let ids = ids.collect::<BTreeSet<_>>();
    let packages = metadata["packages"].as_array()?.iter();
    let selected =
        packages.filter(|package| package["id"].as_str().is_some_and(|id| ids.contains(id)));
    let names = selected.filter_map(|package| package["name"].as_str());
    let excluded =
        |name: &&str| verification.workspace && verification.exclude.iter().any(|e| e == name);
    Some(
        names
            .filter(|name| !excluded(name))
            .map(str::to_string)
            .collect(),
    )
}

/// The packages of `not_covered` tests with their counts, as `name (count),
/// …`, for the evidence's gap.
pub(super) fn uncovered_packages<'a>(packages: impl Iterator<Item = &'a str>) -> String {
    let mut counts = BTreeMap::<&str, usize>::new();
    for package in packages {
        *counts.entry(package).or_default() += 1;
    }
    let counts = counts
        .iter()
        .map(|(package, count)| format!("{package} ({count})"));
    counts.collect::<Vec<_>>().join(", ")
}
