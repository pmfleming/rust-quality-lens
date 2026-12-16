//! Primary public-workflow owner: real CLI, manifest, Cargo execution and artifacts.
#[path = "testing_policy/campaign.rs"]
mod campaign;
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use campaign::{fault_sensitivity, required_owner_policy};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};

/// `rqlens <args>` for the fixture at `root`, run from outside it.
fn invoke(root: &Path, args: &[&str]) -> Result<Output> {
    let mut command = project::command(root, args);
    command.current_dir(root.parent().context("fixture parent")?);
    Ok(command.output()?)
}

fn run(root: &Path, args: &[&str]) -> Result<Output> {
    let output = invoke(root, args)?;
    anyhow::ensure!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

/// `check`, which must succeed; its policy report.
fn check(root: &Path) -> Result<Value> {
    report::policy(&run(root, &["check"])?)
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
    Ok(json!({
        "data": {
            "testing_policy": {
                "status": policy["status"],
                "execution_evidence": policy["execution_evidence"],
                "behaviors": select("behavior_review")?,
                "candidates": select("testing_candidate")?,
                "sensitivity": {
                    "status": policy["sensitivity_status"],
                    "subject_fingerprint": fingerprint,
                    "records": select("fault_experiment")?,
                },
            },
            "findings": select("finding")?,
        },
        "measurement_confidence": artifact["measurement_confidence"],
        "input_fingerprint": artifact["input_fingerprint"],
    }))
}

/// `measure test-quality`; the reviewed policy then.
fn measure_policy(root: &Path) -> Result<Value> {
    run(root, &["measure", "test-quality"])?;
    Ok(review(root)?["data"]["testing_policy"].take())
}

/// The status of the fixture's one behaviour in a reviewed policy.
fn behavior(policy: &Value) -> &Value {
    &policy["behaviors"][0]["status"]
}

fn setup(root: &Path) -> Result<()> {
    project::write_files(
        root,
        &[
            (
                "Cargo.toml",
                "[package]\nname = 'ownership_fixture'\nversion = '0.1.0'\nedition = '2024'\n",
            ),
            ("src/lib.rs", "pub fn value() -> u8 { 42 }\n"),
            (
                "tests/journey.rs",
                "#[test]\nfn journey() { assert_eq!(ownership_fixture::value(), 42); }\n",
            ),
            ("rqlens.toml", &config("")),
            ("testing.toml", manifest()),
        ],
    )
}

/// The fixture's configuration, with `extra` after its testing policy.
fn config(extra: &str) -> String {
    format!(
        "[rust]\nidentity_resolution = 'disabled'\n[testing_policy]\nmanifest = 'testing.toml'\n{extra}"
    )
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
    assert_eq!(behavior(&measure_policy(root)?), "unknown");
    run(root, &["measure", "correctness-run"])?;
    run(root, &["measure", "test-quality"])?;
    let after = review(root)?;
    let policy = &after["data"]["testing_policy"];
    assert_eq!(behavior(policy), "observed_pass", "{policy:#}");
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
    let policy = &stale["data"]["testing_policy"];
    assert_eq!(policy["execution_evidence"], "stale");
    assert_eq!(behavior(policy), "unknown");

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
    let policy = &review["data"]["testing_policy"];
    assert_eq!(policy["execution_evidence"], "partial");
    assert_eq!(behavior(policy), "unknown");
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
    assert_eq!(behavior(&measure_policy(root)?), "unresolved");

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

/// Declares `disposition` in the manifest.
fn declare(root: &Path, disposition: &str) -> Result<()> {
    let manifest = format!("{}{disposition}", manifest());
    project::write_files(root, &[("testing.toml", &manifest)])
}

/// The status of the declared disposition's candidate.
fn candidate_status(root: &Path) -> Result<Value> {
    Ok(measure_policy(root)?["candidates"][0]["candidate_status"].take())
}

fn consolidation_and_reporters(root: &Path) -> Result<()> {
    fs::write(
        root.join("tests/journey.rs"),
        "#[test]\nfn journey() { assert_eq!(ownership_fixture::value(), 42); }\n#[test]\nfn redundant() { assert_eq!(ownership_fixture::value(), 42); }\n",
    )?;
    declare(root, &disposition("consolidate"))?;
    assert_eq!(candidate_status(root)?, "replacement_evidence_required");
    run(root, &["measure", "correctness-run"])?;
    assert_eq!(candidate_status(root)?, "value_review_candidate");
    let policy = check(root)?;
    assert_eq!(policy["passed"], true);
    assert_reporter_agreement(root, &policy, "rust.testing.consolidation-review")
}

/// `sarif` exports the report's test-quality warnings for `rule` as they are.
fn assert_reporter_agreement(root: &Path, policy: &Value, rule: &str) -> Result<()> {
    run(root, &["sarif"])?;
    let analysis = root.join("target/analysis");
    report::assert_sarif_carries(&analysis, policy, "test_quality_warnings", rule)
}

fn low_value_and_retirement(root: &Path) -> Result<()> {
    // Low-value uniqueness does not require replacement execution.
    let low_value = disposition("low_value");
    declare(root, &low_value)?;
    assert_eq!(candidate_status(root)?, "value_review_candidate");
    // A primary owner is not safe to delete just because a disposition says so.
    declare(
        root,
        &low_value.replace("name = \"redundant\"", "name = \"journey\""),
    )?;
    assert_eq!(candidate_status(root)?, "distinct_risk_review_required");

    let retirement = disposition("retire_compatibility");
    declare(root, &retirement)?;
    assert_eq!(candidate_status(root)?, "support_review_required");
    project::write_files(
        root,
        &[
            (
                "support.md",
                "Fixture support withdrawn at fixture-v2 by fixture-maintainer.\n",
            ),
            ("rqlens.toml", &config("evidence_inputs = ['support.md']\n")),
        ],
    )?;
    let withdrawn = format!(
        "{retirement}\n[dispositions.support_decision]\nwithdrawn = true\ndocument = 'support.md'\neffective = 'fixture-v2'\napproved_by = 'fixture-maintainer'\n"
    );
    declare(root, &withdrawn)?;
    assert_eq!(candidate_status(root)?, "retirement_review");
    Ok(())
}

/// Without a policy, test-quality still reports tests whose bodies assert
/// nothing or call nothing it can see, and ignored tests, as advice.
#[test]
fn tests_without_assertions_and_ignored_tests_are_advised() -> Result<()> {
    let source = "pub fn one() -> u8 { 1 }\n#[test]\nfn checked() { assert_eq!(one(), 1); }\n#[test]\nfn unchecked() { one(); }\n#[test]\n#[ignore]\nfn later() { assert_eq!(one(), 1); }\n";
    let root = project::Project::library("advice-fixture", source)?;
    root.run(&["measure", "test-quality"])?;
    let advice = root.query(
        "SELECT rule_id, line, severity FROM finding WHERE tool = 'test-quality' ORDER BY line, rule_id",
    )?;
    let advice = advice
        .iter()
        .map(|row| {
            (
                row["rule_id"].as_str(),
                row["line"].as_u64(),
                row["severity"].as_str(),
            )
        })
        .collect::<Vec<_>>();
    // Each is located at its test attribute.
    let advisory = |rule, line| (Some(rule), Some(line), Some("advisory"));
    assert_eq!(
        advice,
        [
            advisory("rust.test.no-assertion", 4),
            advisory("rust.test.ignored", 6)
        ]
    );
    Ok(())
}
