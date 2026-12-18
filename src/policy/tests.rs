use super::{FailPolicy, evaluate, run_check};
use crate::{config::LensConfig, evidence::InputStatus};
use serde_json::json;
use std::fs;

fn fixture() -> anyhow::Result<(tempfile::TempDir, LensConfig)> {
    crate::test_support::source_project(Some("pub fn value() {}"))
}

fn stored_outcome(config: &LensConfig) -> anyhow::Result<crate::schema::PolicyOutcome> {
    crate::store::Store::open(&config.output_dir)?
        .rows::<crate::schema::PolicyOutcome>("check")?
        .pop()
        .ok_or_else(|| anyhow::anyhow!("no stored policy outcome"))
}

#[test]
fn enabled_policies_require_evidence_and_write_failure_reports() -> anyhow::Result<()> {
    let (_root, config) = fixture()?;
    for policy in [
        FailPolicy::TestFailure,
        FailPolicy::PracticeFailure,
        FailPolicy::ReliabilityFinding,
        FailPolicy::OperationalFailure,
        FailPolicy::Threshold,
    ] {
        assert!(run_check(&config, std::slice::from_ref(&policy), 600.0).is_err());
        let report = evaluate(&config, std::slice::from_ref(&policy), 600.0)?;
        assert_eq!(report["passed"], false);
        let stored = stored_outcome(&config)?;
        assert!(!stored.passed);
        assert!(stored.failed_policies.contains(policy.as_str()));
        assert!(
            report["failed_policies"]
                .as_array()
                .is_some_and(|failed| failed.contains(&json!(policy.as_str())))
        );
        assert!(
            report["input_failures"]
                .as_array()
                .is_some_and(|failures| !failures.is_empty())
        );
    }
    // Optional, unrelated inputs do not make an inspection-only check fail.
    assert!(run_check(&config, &[], 600.0).is_ok());
    Ok(())
}

/// A complete correctness run that passed.
fn passed_run() -> crate::schema::TestRun {
    crate::schema::TestRun {
        test_count: 0,
        integration_count: 0,
        inline_count: 0,
        benchmark_count: 0,
        example_count: 0,
        binary_count: 0,
        layer_count: 0,
        failed: 0,
        unknown: 0,
        not_applicable: 0,
        not_covered: 0,
        run_failed: false,
        compile_failed: false,
        run_status: Some("passed".into()),
        run_duration: None,
        stdout_tail: None,
        stderr_tail: None,
        coverage_module_count: 0,
        layer_ruleset: "rqlens.generic_layers@1".into(),
        test_build: Some("plain".into()),
        observation: Some("executed".into()),
        observed_at: None,
        observed_run: None,
        doc_tests_observed: false,
    }
}

/// Publishes `run` as `config`'s correctness-run evidence.
fn publish_run(
    config: &LensConfig,
    run: crate::schema::TestRun,
    complete: bool,
) -> anyhow::Result<()> {
    let mut rows = crate::measurement::Rows::default();
    rows.add(vec![run]);
    crate::test_support::publish_rows(config, "correctness-run", complete, rows)
}

/// Tests this host does not compile have no status and are no failure.
#[test]
fn tests_the_host_does_not_compile_are_no_test_failure() -> anyhow::Result<()> {
    let (_root, config) = fixture()?;
    let elsewhere = crate::schema::TestRun {
        not_applicable: 3,
        ..passed_run()
    };
    publish_run(&config, elsewhere, true)?;
    assert!(run_check(&config, &[FailPolicy::TestFailure], 600.0).is_ok());
    Ok(())
}

#[test]
fn malformed_partial_and_stale_test_evidence_cannot_pass() -> anyhow::Result<()> {
    let (root, config) = fixture()?;
    let passed = passed_run();
    let publish_run = |run, complete| publish_run(&config, run, complete);
    publish_run(passed.clone(), true)?;
    assert!(run_check(&config, &[FailPolicy::TestFailure], 600.0).is_ok());
    type Change = fn(&mut crate::schema::TestRun);
    let cases: [(&str, Change); 6] = [
        ("no status", |run| run.run_status = None),
        ("unknown", |run| run.unknown = 1),
        ("failed", |run| run.failed = 1),
        ("run failed", |run| run.run_failed = true),
        ("compile failed", |run| run.compile_failed = true),
        ("incomplete", |_| {}),
    ];
    for (case, change) in cases {
        let mut run = passed.clone();
        change(&mut run);
        publish_run(run, case != "incomplete")?;
        let checked = run_check(&config, &[FailPolicy::TestFailure], 600.0);
        assert!(checked.is_err(), "{case}");
    }
    publish_run(passed, true)?;
    fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
    let report = evaluate(&config, &[FailPolicy::TestFailure], 600.0)?;
    assert_eq!(
        report["artifact_status"]["correctness-run"]["status"],
        "stale"
    );
    assert_eq!(report["passed"], false);
    Ok(())
}

#[test]
fn operational_policy_rechecks_observation_age() -> anyhow::Result<()> {
    let (_root, config) = fixture()?;
    let mut rows = crate::measurement::Rows::default();
    rows.add(vec![crate::schema::TelemetryWindow {
        input_path: "telemetry.json".into(),
        input_digest: String::new(),
        window_start: None,
        window_end: crate::clock::rfc3339(crate::clock::now() - crate::clock::Duration::days(30)),
        age_hours: 0,
        max_age_hours: 24,
    }]);
    crate::test_support::publish_rows(&config, "operational-evidence", true, rows)?;
    assert!(run_check(&config, &[FailPolicy::OperationalFailure], 600.0).is_err());
    let evidence = crate::evidence::Evidence::load(&config)?;
    let inputs = super::inputs::Inputs::load(&evidence);
    assert_eq!(
        inputs.status["operational-evidence"].status,
        InputStatus::Stale
    );
    Ok(())
}

#[test]
fn threshold_policy_rejects_unknown_scores() -> anyhow::Result<()> {
    let (_root, config) = fixture()?;
    let node = |total_score: Option<f64>| crate::schema::MapNode {
        id: "lib".into(),
        module_id: "fixture::lib".into(),
        label: "lib".into(),
        module_key: "lib".into(),
        package_name: "fixture".into(),
        target_name: "fixture".into(),
        identity_backend: "syntax".into(),
        path: "src/lib.rs".into(),
        target_kind: "lib".into(),
        entrypoint_kind: None,
        is_entrypoint: false,
        layer: "Unclassified".into(),
        layer_color: "#808080".into(),
        sloc: 1,
        public_api_count: 1,
        outbound_dependencies: 0,
        inbound_dependencies: 0,
        layer_violation_count: 0,
        cycle_member: false,
        maintainability_risk: total_score,
        change_risk: total_score,
        correctness_risk: total_score,
        quality_risk: total_score,
        architectural_risk: 0.0,
        total_score,
        unknown_metrics: if total_score.is_none() {
            "total_score".into()
        } else {
            String::new()
        },
        complexity_score: None,
        test_count: None,
        failed_test_count: None,
        unknown_test_count: None,
        skipped_test_count: None,
        line_coverage_percent: None,
        locality_risk: None,
        leverage_pressure: None,
        churn: 0,
        commit_count: 0,
        contributor_count: 0,
        defect_commit_count: 0,
        cochange_count: 0,
    };
    let publish_map = |total_score| {
        let mut rows = crate::measurement::Rows::default();
        rows.add(vec![node(total_score)]);
        crate::test_support::publish_rows(&config, "map", true, rows)
    };
    publish_map(None)?;
    assert!(run_check(&config, &[FailPolicy::Threshold], 600.0).is_err());
    publish_map(Some(10.0))?;
    assert!(run_check(&config, &[FailPolicy::Threshold], 600.0).is_ok());
    assert!(run_check(&config, &[FailPolicy::Threshold], 1.0).is_err());
    Ok(())
}

/// A configured practice rule is judged only from its executed check, in
/// the evidence of its tier: slow-tier rules read `practices-slow`.
#[test]
fn practice_rules_need_an_executed_check_of_their_tier() -> anyhow::Result<()> {
    let (root, _) = fixture()?;
    let rules = [
        ("rust.official.rustfmt", "passed", "passed"),
        ("rust.official.clippy", "unavailable", "incomplete"),
        ("rust.tests.mutation", "passed", "incomplete"),
    ];
    let configured = rules
        .iter()
        .map(|(rule, ..)| format!("[policy.rules.{rule:?}]\nlevel = 'error'\nmax = 0\n"));
    let path = root.path().join("rqlens.toml");
    let text = format!(
        "source_roots = [\"src\"]\n{}",
        configured.collect::<String>()
    );
    fs::write(&path, text)?;
    let config = LensConfig::load(Some(path))?;
    let mut rows = crate::measurement::Rows::default();
    let checks = rules.iter().map(|(rule, status, _)| {
        serde_json::from_value::<crate::schema::PracticeCheck>(json!({"rule_id": rule,
            "title": rule, "status": status, "severity": "error", "category": "verified-gate"}))
    });
    rows.add(checks.collect::<Result<Vec<_>, _>>()?);
    crate::test_support::publish_rows(&config, "practices", true, rows)?;
    let report = evaluate(&config, &[], 600.0)?;
    for (rule, _, expected) in rules {
        let evaluations = report["policy_rule_evaluations"].as_array();
        let evaluation = evaluations
            .into_iter()
            .flatten()
            .find(|row| row["rule_id"] == rule);
        assert_eq!(
            evaluation.map(|row| &row["status"]),
            Some(&json!(expected)),
            "{rule}"
        );
    }
    Ok(())
}
