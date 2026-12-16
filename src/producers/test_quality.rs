use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;

use crate::config::LensConfig;
use crate::facts::{FileFacts, RunContext, TestFact};

mod helpers;

pub(super) fn produce(
    config: &LensConfig,
    context: &RunContext,
    evidence: &crate::store::Transaction<'_>,
) -> Result<Value> {
    let facts = selected_facts(context);
    let confidence = if context.correctness_paths.is_empty() {
        context.source_confidence()
    } else {
        context.correctness_confidence()
    };
    let helpers = helpers::Helpers::new(facts);
    let mut seen = BTreeSet::new();
    let tests = facts
        .iter()
        .flat_map(|fact| fact.items.tests.iter().map(move |test| (fact, test)))
        .filter(|(fact, test)| {
            seen.insert((
                &fact.package_name,
                &fact.target_name,
                &test.path,
                &test.qualified_name,
            ))
        })
        .map(|(fact, test)| test_row(config, fact, test, helpers.checking_calls(fact, test)))
        .collect::<Vec<_>>();
    let mut findings = tests.iter().flat_map(test_findings).collect::<Vec<_>>();
    let mut confidence = serde_json::from_value(confidence)?;
    let testing_policy = crate::testing_policy::review(
        config,
        &context.snapshot.fingerprint,
        evidence,
        &tests,
        &mut confidence,
        &mut findings,
    )?;
    Ok(json!({
        "testing_policy": testing_policy,
        "summary": summary(&tests, &findings),
        "tests": tests,
        "findings": findings,
        "measurement_confidence": confidence,
    }))
}

/// How many tests and findings there are, and how many tests check nothing
/// recognised or are ignored.
fn summary(tests: &[Value], findings: &[Value]) -> Value {
    json!({
        "test_count": tests.len(),
        "finding_count": findings.len(),
        "assertionless_test_count": tests.iter().filter(|test| !checks(test)).count(),
        "ignored_test_count": tests.iter().filter(|test| test["ignored"] == true).count(),
    })
}

fn selected_facts(context: &RunContext) -> &[FileFacts] {
    if context.correctness_facts.is_empty() {
        &context.source_facts
    } else {
        &context.correctness_facts
    }
}

fn test_row(
    config: &LensConfig,
    fact: &FileFacts,
    test: &TestFact,
    checking_helper_calls: usize,
) -> Value {
    json!({
            "name": test.name,
            "qualified_name": test.qualified_name,
            "path": test.path,
            "relative_path": crate::util::project_relative_path(&config.project_root, &test.path),
            "line": test.line,
            "module_key": test.module_key,
            "module_id": fact.module_id,
            "package_name": fact.package_name,
            "target_name": fact.target_name,
            "identity_backend": fact.identity_backend,
            "assertion_count": test.assertion_count,
            "checking_helper_call_count": checking_helper_calls,
            "sut_call_count": test.sut_call_count,
            "ignored": test.ignored,
    })
}

fn test_findings(test: &Value) -> Vec<Value> {
    let mut findings = Vec::new();
    if !checks(test) {
        findings.push(finding(
            test,
            "rust.test.no-assertion",
            "no check recognized: no assertion, snapshot or ensure macro or assert_* call in this body, and no call resolved by name to a test helper that checks; inspect Result, method and compile-time checks before judging protection, rather than adding assertions to satisfy a count",
        ));
    }
    if test["sut_call_count"] == 0 {
        findings.push(finding(
            test,
            "rust.test.no-sut-call",
            "no subject call recognized directly in this body; inspect indirect execution and the owned behavior before judging test value",
        ));
    }
    if test["ignored"] == true {
        findings.push(finding(test, "rust.test.ignored", "test is ignored; review its required environment and important risk, not test-count targets"));
    }
    findings
}

/// Whether a test row checks: directly in its body, or through a call to a
/// test helper that checks.
fn checks(test: &Value) -> bool {
    test["assertion_count"] != 0 || test["checking_helper_call_count"] != 0
}

fn finding(test: &Value, rule_id: &str, message: &str) -> Value {
    json!({
        "rule_id": rule_id,
        "category": "static-finding",
        "kind": "test-quality",
        "severity": "advisory",
        "path": test["path"],
        "line": test["line"],
        "module_key": test["module_key"],
        "module_id": test["module_id"],
        "package_name": test["package_name"],
        "message": message,
        "source": "rqlens_test_quality",
    })
}
