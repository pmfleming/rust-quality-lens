use super::{FailPolicy, evaluate, run_check};
use crate::measurement::MODEL_VERSION;
use crate::util::write_json;
use crate::{config::LensConfig, contracts::InputStatus};
use serde_json::{Value, json};
use std::fs;

fn fixture() -> anyhow::Result<(tempfile::TempDir, LensConfig)> {
    crate::test_support::source_project(Some("pub fn value() {}"))
}

fn document(config: &LensConfig, tool: &str, data: Value) -> Value {
    json!({
        "schema_version": if matches!(tool, "performance" | "operational-evidence" | "repository-outcomes") { 1 } else { 3 },
        "risk_model_version": MODEL_VERSION, "tool": tool,
        "measurement_confidence": {"complete": true, "partial": false},
        "input_fingerprint": config.input_fingerprint(),
        "data": data,
    })
}

/// Publishes a fixture document the way `measure` does.
fn publish(config: &LensConfig, tool: &str, file: &str, document: &Value) -> anyhow::Result<()> {
    let snapshot = crate::measurement::InputSnapshot::capture(config);
    crate::measurement::publish(
        config,
        &snapshot,
        &[crate::measurement::Publication::new(
            tool.into(),
            file,
            document.clone(),
        )],
    )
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

#[test]
fn malformed_partial_and_stale_test_evidence_cannot_pass() -> anyhow::Result<()> {
    let (root, config) = fixture()?;
    let passed = crate::schema::TestRun {
        test_count: 0,
        integration_count: 0,
        inline_count: 0,
        benchmark_count: 0,
        example_count: 0,
        binary_count: 0,
        layer_count: 0,
        failed: 0,
        unknown: 0,
        run_failed: false,
        compile_failed: false,
        run_status: Some("passed".into()),
        run_duration: None,
        stdout_tail: None,
        stderr_tail: None,
        coverage_module_count: 0,
        layer_ruleset: "rqlens.generic_layers@1".into(),
    };
    let publish_run = |run: crate::schema::TestRun, complete: bool| {
        let mut rows = crate::measurement::Rows::default();
        rows.add(vec![run]);
        crate::test_support::publish_rows(&config, "correctness-run", complete, rows)
    };
    publish_run(passed.clone(), true)?;
    assert!(run_check(&config, &[FailPolicy::TestFailure], 600.0).is_ok());
    for (run, complete) in [
        (
            crate::schema::TestRun {
                run_status: None,
                ..passed.clone()
            },
            true,
        ),
        (
            crate::schema::TestRun {
                unknown: 1,
                ..passed.clone()
            },
            true,
        ),
        (
            crate::schema::TestRun {
                failed: 1,
                ..passed.clone()
            },
            true,
        ),
        (
            crate::schema::TestRun {
                run_failed: true,
                ..passed.clone()
            },
            true,
        ),
        (
            crate::schema::TestRun {
                compile_failed: true,
                ..passed.clone()
            },
            true,
        ),
        (passed.clone(), false),
    ] {
        publish_run(run.clone(), complete)?;
        assert!(
            run_check(&config, &[FailPolicy::TestFailure], 600.0).is_err(),
            "{run:?} complete={complete}"
        );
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
    let mut evidence = document(
        &config,
        "operational-evidence",
        json!({"records": [{"status": "healthy"}]}),
    );
    evidence["telemetry_input"] = json!({
        "window": {"end": (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339()},
        "max_age_hours": 24
    });
    write_json(
        &config.output_dir.join("operational_evidence.json"),
        &evidence,
    )?;
    assert!(run_check(&config, &[FailPolicy::OperationalFailure], 600.0).is_err());
    let evidence = crate::evidence::Evidence::load(&config)?;
    let inputs = super::inputs::Inputs::load(&config, &evidence);
    assert_eq!(
        inputs.status["operational-evidence"].status,
        InputStatus::Stale
    );
    Ok(())
}

#[test]
fn threshold_policy_rejects_unknown_scores() -> anyhow::Result<()> {
    let (_root, config) = fixture()?;
    let mut map = document(
        &config,
        "map",
        json!({"graph": {"nodes": [{"data": {"id": "lib", "total_score": null}}]}}),
    );
    publish(&config, "map", "map.json", &map)?;
    assert!(run_check(&config, &[FailPolicy::Threshold], 600.0).is_err());
    map["data"]["graph"]["nodes"][0]["data"]["total_score"] = json!(10.0);
    publish(&config, "map", "map.json", &map)?;
    assert!(run_check(&config, &[FailPolicy::Threshold], 600.0).is_ok());
    assert!(run_check(&config, &[FailPolicy::Threshold], 1.0).is_err());
    Ok(())
}
