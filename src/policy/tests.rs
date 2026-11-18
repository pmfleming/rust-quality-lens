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
    let path = config.output_dir.join("correctness_review.json");
    let valid = document(
        &config,
        "correctness-run",
        json!({
            "summary": {"failed": 0, "run_failed": false, "compile_failed": false, "unknown": 0, "last_run": {"status": "passed"}}, "tests": []
        }),
    );
    publish(
        &config,
        "correctness-run",
        "correctness_review.json",
        &valid,
    )?;
    assert!(run_check(&config, &[FailPolicy::TestFailure], 600.0).is_ok());
    for (pointer, replacement) in [
        ("/schema_version", Value::Null),
        ("/data/summary/last_run", Value::Null),
        ("/data/summary/unknown", json!(1)),
        ("/data/summary/failed", json!("0")),
        ("/data/summary/run_failed", Value::Null),
        ("/data/summary/compile_failed", json!(true)),
        (
            "/measurement_confidence",
            json!({"complete": false, "partial": true}),
        ),
    ] {
        let mut invalid = valid.clone();
        *invalid
            .pointer_mut(pointer)
            .ok_or_else(|| anyhow::anyhow!("missing test pointer"))? = replacement;
        publish(
            &config,
            "correctness-run",
            "correctness_review.json",
            &invalid,
        )?;
        assert!(
            run_check(&config, &[FailPolicy::TestFailure], 600.0).is_err(),
            "{pointer}"
        );
    }
    fs::write(&path, "{broken")?;
    assert!(run_check(&config, &[FailPolicy::TestFailure], 600.0).is_err());
    publish(
        &config,
        "correctness-run",
        "correctness_review.json",
        &valid,
    )?;
    fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
    let report = evaluate(&config, &[FailPolicy::TestFailure], 600.0)?;
    assert_eq!(
        report["artifact_status"]["correctness-run"]["status"],
        "stale"
    );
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
