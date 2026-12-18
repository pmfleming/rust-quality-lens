//! Test inventory, attribution to production modules and execution status.
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::config::LensConfig;
use crate::evidence::InputStatus;
use crate::evidence::coverage;
use crate::facts::{
    FileFacts, RunContext, TestFact, TestStatus, resolve_dependency, test_statuses,
};
use crate::measurement::{
    Produced, RULESET_ID, RULESET_VERSION, Rows, classify_path, module_for_path,
    test_kind_for_path, title_from_name,
};
use crate::schema::{TestCase, TestLayer, TestRun};
use crate::store::Transaction;
use crate::util::project_relative_path;

mod unobserved;
use unobserved::{NOT_APPLICABLE, NOT_COVERED, Unobserved};

pub(super) fn produce(
    config: &LensConfig,
    context: &RunContext,
    evidence: &Transaction<'_>,
    run: bool,
) -> Result<Produced> {
    let mut confidence = context.correctness_confidence();
    let checkpoints = ["before the test run", "after the test run"];
    let observation = run
        .then(|| context.observe_tests(config, evidence, "correctness-run", checkpoints, true))
        .transpose()?;
    let statuses = observation
        .as_ref()
        .map(|observation| test_statuses(&observation.outcome))
        .unwrap_or_default();
    let build = observation.as_ref().map(|observation| observation.build);
    let covered = Covered::load(context, evidence, &mut confidence)?;
    let statuses = Statuses {
        observed: &statuses,
        unobserved: Unobserved::of(config, &context.correctness_facts),
    };
    let tests = all_tests(config, context, &statuses, &covered, build);
    let layers = layer_rows(&tests);
    let mut summary = run_summary(&tests, layers.len(), statuses.observed, covered.files);
    if observation.is_some() && summary.not_covered > 0 {
        mark_not_covered(&mut confidence, &tests, &statuses.unobserved);
    }
    if let Some(observation) = &observation {
        summary.test_build = Some(observation.build.to_string());
        summary.observation = Some(observation.origin.to_string());
        summary.observed_at = Some(observation.observed_at.clone());
        summary.observed_run = observation.run.clone();
        summary.doc_tests_observed = observation.doc_tests_observed(config);
    }
    let mut rows = Rows::default();
    rows.add(tests).add(layers).add(vec![summary]);
    Ok(Produced::rows_with_confidence(rows, confidence))
}

/// The tests of every parsed correctness fact, each with its status and,
/// when that was observed, the `build` it was observed in.
fn all_tests(
    config: &LensConfig,
    context: &RunContext,
    statuses: &Statuses<'_>,
    covered: &Covered,
    build: Option<&str>,
) -> Vec<TestCase> {
    let facts = context.correctness_facts.iter();
    let facts = facts.filter(|fact| fact.parse_status == "ok");
    let tests = facts.flat_map(|fact| file_tests(config, context, fact, statuses, covered));
    let tests = tests.map(|mut test| {
        test.test_build = build
            .filter(|_| observed(&test.last_status))
            .map(str::to_string);
        test
    });
    tests.collect()
}

/// Measured production modules, and those with executed lines in fresh
/// aggregate coverage by key and by identity.
struct Covered {
    source_modules: BTreeSet<String>,
    keys: BTreeSet<String>,
    ids: BTreeSet<String>,
    /// Files with executed lines.
    files: usize,
}

impl Covered {
    /// Stale coverage counts nothing as covered and marks `confidence` partial.
    fn load(
        context: &RunContext,
        evidence: &Transaction<'_>,
        confidence: &mut Value,
    ) -> Result<Self> {
        let coverage = coverage::state(evidence, &context.snapshot.fingerprint);
        if coverage.status == InputStatus::Stale {
            mark_stale_coverage(confidence);
        }
        let mut covered = if coverage.status == InputStatus::Available {
            coverage::file_metrics(evidence)?
        } else {
            Vec::new()
        };
        covered.retain(|file| file.covered > 0);
        Ok(Self {
            source_modules: context
                .source_facts
                .iter()
                .filter(|fact| fact.parse_status == "ok")
                .map(|fact| fact.module_key.clone())
                .collect(),
            keys: covered
                .iter()
                .filter_map(|file| file.module_key.clone())
                .collect(),
            ids: covered
                .iter()
                .filter_map(|file| file.module_id.clone())
                .collect(),
            files: covered.len(),
        })
    }
}

/// Rows for the tests in one file, with the production modules they test and
/// which of those coverage saw executed.
fn file_tests(
    config: &LensConfig,
    context: &RunContext,
    fact: &FileFacts,
    statuses: &Statuses<'_>,
    covered: &Covered,
) -> Vec<TestCase> {
    let tested = tested_modules(config, fact, &covered.source_modules);
    let tested_ids = context
        .source_facts
        .iter()
        .filter(|source| {
            source.package_name == fact.package_name && tested.contains(&source.module_key)
        })
        .map(|source| source.module_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let observed = |modules: &[String], covered: &BTreeSet<String>| {
        let seen = modules
            .iter()
            .filter(|module| covered.contains(module.as_str()));
        seen.cloned().collect::<Vec<_>>().join(",")
    };
    fact.items
        .tests
        .iter()
        .map(|test| {
            let mut row = test_row(config, fact, test, &tested, &tested_ids, statuses);
            row.coverage_observed_modules = observed(&tested, &covered.keys);
            row.coverage_observed_module_ids = observed(&tested_ids, &covered.ids);
            row
        })
        .collect()
}

/// The statuses a run observed, by the keys libtest names tests with, and
/// what decides the status of a test it did not observe.
struct Statuses<'a> {
    observed: &'a HashMap<String, TestStatus>,
    unobserved: Unobserved,
}

impl Statuses<'_> {
    /// The status of `test`, of `package`, that the run reported under one of
    /// `keys`, with its duration, or else the status it has without one and
    /// why.
    fn of(
        &self,
        test: &TestFact,
        package: &str,
        keys: &[String],
    ) -> (String, Option<f64>, Option<String>) {
        match status_for_test(self.observed, keys, &test.qualified_name) {
            Some(status) => (status.status.clone(), status.duration, None),
            None => {
                let (status, reason) = self.unobserved.status(test, package);
                (status.to_string(), None, reason)
            }
        }
    }
}

/// Whether `status` was observed in a run.
fn observed(status: &str) -> bool {
    !matches!(status, "unknown" | NOT_APPLICABLE | NOT_COVERED)
}

/// Marks a run's `confidence` partial for the tests in packages its command
/// does not select: they were not executed, which no status says.
fn mark_not_covered(confidence: &mut Value, tests: &[TestCase], unobserved: &Unobserved) {
    let Some(object) = confidence.as_object_mut() else {
        return;
    };
    let uncovered = tests.iter().filter(|test| test.last_status == NOT_COVERED);
    let count = uncovered.clone().count();
    let packages = unobserved::uncovered_packages(uncovered.map(|test| &*test.defining_package));
    object.insert("complete".to_string(), Value::Bool(false));
    object.insert("partial".to_string(), Value::Bool(true));
    if let Some(missing) = object
        .entry("missing_input")
        .or_insert_with(|| json!([]))
        .as_array_mut()
    {
        missing.push(Value::String(format!(
            "{count} tests were not executed: {} does not select their packages, {packages}; add the packages to the workspace or leave them out of the source roots",
            unobserved.command()
        )));
    }
}

fn mark_stale_coverage(confidence: &mut Value) {
    let Some(object) = confidence.as_object_mut() else {
        return;
    };
    object.insert("complete".to_string(), Value::Bool(false));
    object.insert("partial".to_string(), Value::Bool(true));
    if let Some(stale) = object
        .entry("stale_input")
        .or_insert_with(|| json!([]))
        .as_array_mut()
    {
        stale.push(Value::String(
            "coverage.json input fingerprint is stale".to_string(),
        ));
    }
}

fn test_row(
    config: &LensConfig,
    fact: &FileFacts,
    test: &TestFact,
    tested_modules: &[String],
    tested_module_ids: &[String],
    statuses: &Statuses<'_>,
) -> TestCase {
    let path = project_relative_path(&config.project_root, &test.path);
    let qualified_name = test.qualified_name.clone();
    let id = format!("{path}::{qualified_name}");
    let status_keys = status_keys(&id, &path, test, &qualified_name, &test.name);
    let (last_status, last_duration, status_reason) =
        statuses.of(test, &fact.package_name, &status_keys);
    TestCase {
        name: test.name.clone(),
        line: test.line,
        layer: classify_path(&path).to_string(),
        module: tested_modules.first().cloned().unwrap_or_else(|| {
            if test.module_key.is_empty() {
                module_for_path(&test.path)
            } else {
                test.module_key.clone()
            }
        }),
        tested_modules: tested_modules.join(","),
        tested_module_ids: tested_module_ids.join(","),
        coverage_observed_modules: String::new(),
        coverage_observed_module_ids: String::new(),
        defining_package: fact.package_name.clone(),
        defining_target: fact.target_name.clone(),
        identity_backend: fact.identity_backend.clone(),
        description: title_from_name(&test.name),
        kind: test_kind_for_path(&path).to_string(),
        last_status,
        last_duration,
        test_build: None,
        status_reason,
        command: format!(
            "cargo test --package {} {} -- --exact",
            fact.package_name, test.qualified_name
        ),
        id,
        qualified_name,
        path,
    }
}

fn tested_modules(
    config: &LensConfig,
    fact: &FileFacts,
    source_modules: &BTreeSet<String>,
) -> Vec<String> {
    let module_keys = source_modules.iter().cloned().collect::<Vec<_>>();
    let mut targets = BTreeSet::new();

    if let Some(module) = nearest_source_module(&fact.module_key, source_modules) {
        targets.insert(module);
    }

    let mut crate_names = crate_names(config);
    crate_names.insert(fact.package_name.clone());
    crate_names.insert(fact.package_name.replace('-', "_"));
    for raw in &fact.graph.dependencies {
        let normalized = crate_names
            .iter()
            .find_map(|name| raw.strip_prefix(&format!("{name}::")))
            .unwrap_or(raw);
        if let Some(module) = resolve_dependency(normalized, &fact.module_key, &module_keys) {
            targets.insert(module);
        }
    }
    targets.into_iter().collect()
}

fn crate_names(config: &LensConfig) -> BTreeSet<String> {
    let mut names = BTreeSet::from([
        config.project_name.clone(),
        config.project_name.replace('-', "_"),
    ]);
    if let Ok(text) = std::fs::read_to_string(config.project_root.join("Cargo.toml"))
        && let Ok(manifest) = toml::from_str::<toml::Value>(&text)
        && let Some(name) = manifest
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(toml::Value::as_str)
    {
        names.insert(name.to_string());
        names.insert(name.replace('-', "_"));
    }
    names
}

fn nearest_source_module(module: &str, source_modules: &BTreeSet<String>) -> Option<String> {
    let mut candidate = module.to_string();
    loop {
        if source_modules.contains(&candidate) {
            return Some(candidate);
        }
        let (parent, _) = candidate.rsplit_once("::")?;
        candidate = parent.to_string();
    }
}

fn status_keys(
    id: &str,
    path: &str,
    test: &TestFact,
    qualified_name: &str,
    name: &str,
) -> Vec<String> {
    vec![
        id.to_string(),
        format!("{path}::{qualified_name}"),
        format!("{}::{}", test.module_key, test.name),
        qualified_name.to_string(),
        name.to_string(),
    ]
}

fn layer_rows(tests: &[TestCase]) -> Vec<TestLayer> {
    let mut by_layer: BTreeMap<&str, BTreeMap<&str, u64>> = BTreeMap::new();
    for test in tests {
        let entry = by_layer.entry(test.layer.as_str()).or_default();
        *entry.entry("total").or_default() += 1;
        *entry.entry(test.last_status.as_str()).or_default() += 1;
    }
    by_layer
        .into_iter()
        .map(|(layer, counts)| {
            let count = |key: &str| counts.get(key).copied().unwrap_or(0);
            let (total, failed) = (count("total"), count("failed"));
            TestLayer {
                name: layer.to_string(),
                total,
                passed: count("passed"),
                failed,
                skipped: count("skipped"),
                unknown: count("unknown"),
                not_applicable: count(NOT_APPLICABLE),
                not_covered: count(NOT_COVERED),
                failed_ratio: if total == 0 {
                    0.0
                } else {
                    failed as f64 / total as f64
                },
            }
        })
        .collect()
}

fn run_summary(
    tests: &[TestCase],
    layer_count: usize,
    statuses: &HashMap<String, TestStatus>,
    coverage_module_count: usize,
) -> TestRun {
    let run = statuses.get("__run__");
    let run_status = run.map(|status| status.status.as_str());
    let count = |kind: &str| tests.iter().filter(|test| test.kind == kind).count();
    let count_status = |status: &str| {
        tests
            .iter()
            .filter(|test| test.last_status == status)
            .count()
    };
    TestRun {
        test_count: tests.len(),
        integration_count: count("integration"),
        inline_count: count("inline"),
        benchmark_count: count("benchmark"),
        example_count: count("example"),
        binary_count: count("binary"),
        layer_count,
        failed: tests
            .iter()
            .filter(|test| test.last_status == "failed")
            .count(),
        unknown: tests
            .iter()
            .filter(|test| test.last_status == "unknown")
            .count(),
        not_applicable: count_status(NOT_APPLICABLE),
        not_covered: count_status(NOT_COVERED),
        run_failed: run_status.is_some_and(|status| status != "passed"),
        compile_failed: run_status == Some("compile_failed"),
        run_status: run_status.map(str::to_string),
        run_duration: run.and_then(|status| status.duration),
        stdout_tail: run.and_then(|status| status.stdout_tail.clone()),
        stderr_tail: run.and_then(|status| status.stderr_tail.clone()),
        coverage_module_count,
        layer_ruleset: format!("{RULESET_ID}@{RULESET_VERSION}"),
        test_build: None,
        observation: None,
        observed_at: None,
        observed_run: None,
        doc_tests_observed: false,
    }
}

fn status_for_test<'a>(
    statuses: &'a HashMap<String, TestStatus>,
    exact_keys: &[String],
    qualified_name: &str,
) -> Option<&'a TestStatus> {
    for key in exact_keys {
        if let Some(status) = statuses.get(key) {
            return Some(status);
        }
    }

    let suffix = format!("::{qualified_name}");
    let mut matches = statuses
        .iter()
        .filter(|(key, _)| key.ends_with(&suffix))
        .map(|(_, status)| status);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::status_for_test;
    use crate::facts::TestStatus;

    fn status(status: &str) -> TestStatus {
        TestStatus {
            status: status.to_string(),
            duration: None,
            stdout_tail: None,
            stderr_tail: None,
        }
    }

    #[test]
    fn status_lookup_requires_an_exact_or_unambiguous_match() {
        for (entries, key, expected) in [
            (
                vec![("tests::case", "passed"), ("module::tests::case", "failed")],
                "tests::case",
                Some("passed"),
            ),
            (
                vec![("module::tests::case", "passed")],
                "other.rs::tests::case",
                Some("passed"),
            ),
            (
                vec![
                    ("one::tests::case", "passed"),
                    ("two::tests::case", "failed"),
                ],
                "",
                None,
            ),
        ] {
            let statuses = entries
                .into_iter()
                .map(|(key, value)| (key.to_string(), status(value)))
                .collect();
            let keys = if key.is_empty() {
                vec![]
            } else {
                vec![key.to_string()]
            };
            let found = status_for_test(&statuses, &keys, "tests::case");
            assert_eq!(
                found.map(|status| status.status.as_str()),
                expected,
                "lookup keys: {keys:?}"
            );
        }
    }
}
