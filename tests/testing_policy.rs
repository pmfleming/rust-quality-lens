//! Primary public-workflow owner: real CLI, manifest, Cargo execution and artifacts.
#[path = "testing_policy/campaign.rs"]
mod campaign;
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/report.rs"]
mod report;
use anyhow::{Context, Result};
use campaign::{fault_sensitivity, required_owner_policy};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .env("RQLENS_RUNS_DB", "off")
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root.parent().context("fixture parent")?)
        .output()?;
    report::keep(&root.join("target/analysis"), args, &output.stdout);
    Ok(output)
}

fn run(root: &Path, args: &[&str]) -> Result<()> {
    let output = invoke(root, args)?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// The stored test-quality evidence in the shape tests inspect:
/// `{data: {testing_policy, findings}, measurement_confidence, input_fingerprint}`.
fn review(root: &Path) -> Result<Value> {
    let config = root.join("rqlens.toml");
    let select = |table: &str| evidence::tool_rows(&config, table, "test-quality");
    let artifact = evidence::document(&config, "test-quality", "test_quality")?;
    let policy = select("testing_policy_review")?
        .into_iter()
        .next()
        .unwrap_or_default();
    let fingerprint = policy["subject_fingerprint"]
        .as_str()
        .map(serde_json::from_str::<Value>)
        .transpose()?
        .unwrap_or_default();
    let behaviors = select("behavior_review")?;
    Ok(json!({
        "data": {
            "testing_policy": {
                "status": policy["status"],
                "execution_evidence": policy["execution_evidence"],
                "behaviors": behaviors,
                "candidates": select("testing_candidate")?,
                "sensitivity": {
                    "status": policy["sensitivity_status"],
                    "subject_fingerprint": fingerprint,
                    "records": select("fault_experiment")?,
                },
            },
            "findings": evidence::query(&config, "SELECT * FROM finding WHERE tool = 'test-quality'")?,
        },
        "measurement_confidence": artifact["measurement_confidence"],
        "input_fingerprint": artifact["input_fingerprint"],
    }))
}

fn setup(root: &Path) -> Result<()> {
    fs::create_dir_all(root.join("src"))?;
    fs::create_dir_all(root.join("tests"))?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'ownership_fixture'\nversion = '0.1.0'\nedition = '2024'\n",
    )?;
    fs::write(root.join("src/lib.rs"), "pub fn value() -> u8 { 42 }\n")?;
    fs::write(
        root.join("tests/journey.rs"),
        "#[test]\nfn journey() { assert_eq!(ownership_fixture::value(), 42); }\n",
    )?;
    fs::write(
        root.join("rqlens.toml"),
        "[rust]\nidentity_resolution = 'disabled'\n[testing_policy]\nmanifest = 'testing.toml'\n",
    )?;
    fs::write(root.join("testing.toml"), manifest())?;
    Ok(())
}

fn manifest() -> &'static str {
    r#"version = 1
[[behaviors]]
id = "answer"
description = "External answer remains correct"
risks = ["public_contract"]
requirement = "fixture public answer contract"
scope = "default Cargo host tests"
expectations = ["answer is 42"]
real_boundaries = ["public library implementation"]
reviewer = "fixture-maintainer"
review_revision = "fixture-v1"
required = true
[behaviors.owner]
role = "integration"
rationale = "Real public call, no replaced implementation"
tests = [{package = "ownership_fixture", target = "journey", path = "tests/journey.rs", name = "journey"}]
"#
}

#[test]
fn ownership_review_uses_real_execution_and_rejects_stale_claims() -> Result<()> {
    let root = tempfile::tempdir()?;
    setup(root.path())?;
    ownership_execution(root.path())?;
    invalid_owner_declarations(root.path())?;
    consolidation_and_reporters(root.path())?;
    low_value_and_retirement(root.path())
}

#[test]
fn required_ownership_gate_is_fail_closed() -> Result<()> {
    let root = tempfile::tempdir()?;
    required_owner_policy(root.path())
}

#[test]
fn fault_reports_preserve_scoped_sensitivity() -> Result<()> {
    let root = tempfile::tempdir()?;
    fault_sensitivity(root.path())
}

fn ownership_execution(root: &Path) -> Result<()> {
    run(root, &["measure", "test-quality"])?;
    let before = review(root)?;
    assert_eq!(
        before["data"]["testing_policy"]["behaviors"][0]["status"],
        "unknown"
    );
    run(root, &["measure", "correctness-run"])?;
    run(root, &["measure", "test-quality"])?;
    let after = review(root)?;
    let policy = &after["data"]["testing_policy"];
    assert_eq!(
        policy["behaviors"][0]["status"], "observed_pass",
        "{policy:#}"
    );
    assert_eq!(policy["execution_evidence"], "passed");
    assert!(
        after["data"]["findings"]
            .as_array()
            .context("findings")?
            .iter()
            .all(|row| row["rule_id"] == "rust.testing.sensitivity-review")
    );

    // Non-Rust policy input changes invalidate execution; no inferred re-pass.
    fs::write(
        root.join("testing.toml"),
        format!("{}\n# reviewed anew\n", manifest()),
    )?;
    run(root, &["measure", "test-quality"])?;
    let stale = review(root)?;
    assert_ne!(
        after["input_fingerprint"]["digest"],
        stale["input_fingerprint"]["digest"]
    );
    assert_eq!(
        stale["data"]["testing_policy"]["execution_evidence"],
        "stale"
    );
    assert_eq!(
        stale["data"]["testing_policy"]["behaviors"][0]["status"],
        "unknown"
    );

    partial_inventory_guides_review(root)
}

fn partial_inventory_guides_review(root: &Path) -> Result<()> {
    let source = root.join("src/lib.rs");
    let original = fs::read_to_string(&source)?;
    fs::write(
        &source,
        format!(
            "{original}\nmacro_rules! extra {{ () => {{ pub fn marker() {{}} }} }} extra!();\n"
        ),
    )?;
    run(root, &["measure", "correctness-run"])?;
    run(root, &["measure", "test-quality"])?;
    let run = evidence::query(
        &root.join("rqlens.toml"),
        "SELECT run_status FROM test_run WHERE tool = 'correctness-run'",
    )?;
    assert_eq!(run[0]["run_status"], "passed");
    let review = review(root)?;
    assert_eq!(
        review["data"]["testing_policy"]["execution_evidence"],
        "partial"
    );
    assert_eq!(
        review["data"]["testing_policy"]["behaviors"][0]["status"],
        "unknown"
    );
    assert!(
        review["data"]["findings"]
            .as_array()
            .context("findings")?
            .iter()
            .any(|finding| finding["rule_id"] == "rust.testing.owner-review"
                && finding["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("correctness-run")))
    );
    fs::write(source, original)?;
    Ok(())
}

fn invalid_owner_declarations(root: &Path) -> Result<()> {
    // Exact target selection: the same test name cannot satisfy another target.
    fs::write(
        root.join("testing.toml"),
        manifest().replace("target = \"journey\"", "target = \"other\""),
    )?;
    run(root, &["measure", "test-quality"])?;
    assert_eq!(
        review(root)?["data"]["testing_policy"]["behaviors"][0]["status"],
        "unresolved"
    );

    fs::write(root.join("testing.toml"), "version = 999\nbehaviors = []\n")?;
    run(root, &["measure", "test-quality"])?;
    let invalid = review(root)?;
    assert_eq!(invalid["data"]["testing_policy"]["status"], "unavailable");
    assert_eq!(invalid["measurement_confidence"]["complete"], false);
    Ok(())
}

fn disposition(action: &str) -> String {
    format!(
        r#"
[[dispositions]]
id = "redundant-family"
behavior = "answer"
action = "{action}"
tests = [{{package = "ownership_fixture", target = "journey", path = "tests/journey.rs", name = "redundant"}}]
reason = "Same public answer, no distinct risk"
reviewer = "fixture-maintainer"
review_revision = "fixture-v1"
preserved_risks = ["Public contract remains owned by journey"]
estimated_effort_hours = 0.5
"#
    )
}

fn candidate_status(root: &Path) -> Result<Value> {
    run(root, &["measure", "test-quality"])?;
    Ok(review(root)?["data"]["testing_policy"]["candidates"][0]["candidate_status"].clone())
}

fn consolidation_and_reporters(root: &Path) -> Result<()> {
    fs::write(
        root.join("tests/journey.rs"),
        "#[test]\nfn journey() { assert_eq!(ownership_fixture::value(), 42); }\n#[test]\nfn redundant() { assert_eq!(ownership_fixture::value(), 42); }\n",
    )?;
    fs::write(
        root.join("testing.toml"),
        format!("{}{}", manifest(), disposition("consolidate")),
    )?;
    assert_eq!(candidate_status(root)?, "replacement_evidence_required");
    run(root, &["measure", "correctness-run"])?;
    assert_eq!(candidate_status(root)?, "value_review_candidate");
    run(root, &["check"])?;
    assert_reporter_agreement(root, "rust.testing.consolidation-review")?;
    assert_eq!(policy_report(root)?["passed"], true);
    Ok(())
}

fn assert_reporter_agreement(root: &Path, rule: &str) -> Result<()> {
    run(root, &["sarif"])?;
    let policy = policy_report(root)?;
    let sarif: Value = serde_json::from_str(&fs::read_to_string(
        root.join("target/analysis/rqlens.sarif"),
    )?)?;
    let warning = policy["test_quality_warnings"]
        .as_array()
        .context("warnings")?
        .iter()
        .find(|row| row["rule_id"] == rule)
        .context("candidate warning")?;
    let exported = sarif["runs"][0]["results"]
        .as_array()
        .context("results")?
        .iter()
        .find(|row| row["ruleId"] == rule)
        .context("SARIF candidate")?;
    assert_eq!(exported["properties"]["rqlens_finding"], *warning);
    Ok(())
}

fn low_value_and_retirement(root: &Path) -> Result<()> {
    // Low-value uniqueness does not require replacement execution.
    fs::write(
        root.join("testing.toml"),
        format!("{}{}", manifest(), disposition("low_value")),
    )?;
    assert_eq!(candidate_status(root)?, "value_review_candidate");
    // A primary owner is not safe to delete just because a disposition says so.
    fs::write(
        root.join("testing.toml"),
        format!(
            "{}{}",
            manifest(),
            disposition("low_value").replace("name = \"redundant\"", "name = \"journey\"")
        ),
    )?;
    assert_eq!(candidate_status(root)?, "distinct_risk_review_required");

    compatibility_retirement(root)
}

fn compatibility_retirement(root: &Path) -> Result<()> {
    let retirement = format!("{}{}", manifest(), disposition("retire_compatibility"));
    fs::write(root.join("testing.toml"), &retirement)?;
    assert_eq!(candidate_status(root)?, "support_review_required");
    fs::write(
        root.join("support.md"),
        "Fixture support withdrawn at fixture-v2 by fixture-maintainer.\n",
    )?;
    fs::write(
        root.join("rqlens.toml"),
        "[rust]\nidentity_resolution = 'disabled'\n[testing_policy]\nmanifest = 'testing.toml'\nevidence_inputs = ['support.md']\n",
    )?;
    fs::write(
        root.join("testing.toml"),
        format!(
            "{retirement}\n[dispositions.support_decision]\nwithdrawn = true\ndocument = 'support.md'\neffective = 'fixture-v2'\napproved_by = 'fixture-maintainer'\n"
        ),
    )?;
    assert_eq!(candidate_status(root)?, "retirement_review");
    Ok(())
}

/// The last kept `check`/`enforce` report.
fn policy_report(root: &Path) -> Result<Value> {
    evidence::file(&root.join("target/analysis"), "policy_report.json")
}
