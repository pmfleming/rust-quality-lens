//! Real, isolated Cargo fixtures for the producer/enforcement boundary.
use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const CLEAN: &str = "pub fn answer() -> u8 {\n    42\n}\n";

fn fixture(source: &str, rules: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = 'style-enforcement-fixture'\nversion = '0.0.0'\nedition = '2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = 'disabled'\n[verification]\ntimeout_seconds = 30\n{rules}"
        ),
    )?;
    Ok(root)
}

fn invoke(root: &Path, arguments: &[&str], success: bool) -> Result<Output> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(arguments)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    assert_eq!(
        output.status.success(),
        success,
        "{arguments:?}: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    Ok(output)
}

fn report(root: &Path, file: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
}

fn practice_status(document: &Value, rule: &str) -> Result<Value> {
    let data = document.get("data").context("practices envelope data")?;
    let check = data["checks"]
        .as_array()
        .context("practice checks")?
        .iter()
        .find(|check| check["rule_id"] == rule)
        .context("requested practice check")?;
    Ok(check["status"].clone())
}

#[test]
fn practices_only_publishes_fresh_passing_evidence_and_policy() -> Result<()> {
    let root = fixture(CLEAN, "")?;
    // Invalid previous reports must be replaced, not reused as enforcement input.
    fs::create_dir(root.path().join("analysis"))?;
    for file in ["rust_practices.json", "policy_report.json"] {
        fs::write(root.path().join("analysis").join(file), "stale sentinel")?;
    }
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    let practices = report(root.path(), "rust_practices.json")?;
    for rule in [
        "rust.official.rustfmt",
        "rust.official.cargo-check",
        "rust.official.clippy",
        "rust.official.tests",
        "rust.official.doctests",
        "rust.official.rustdoc",
    ] {
        assert_eq!(practice_status(&practices, rule)?, "passed", "{rule}");
    }
    let policy = report(root.path(), "policy_report.json")?;
    assert_eq!(policy["passed"], true);
    assert_eq!(
        policy["enabled_policies"],
        serde_json::json!(["practice-failure"])
    );
    assert_eq!(policy["failed_policies"], serde_json::json!([]));
    assert!(!root.path().join("analysis/hotspots.json").exists());
    Ok(())
}

#[test]
fn verify_is_report_only_but_enforce_blocks_and_recovers_after_format_fix() -> Result<()> {
    let root = fixture("pub fn answer()->u8{42}\n", "")?;
    let verified = invoke(root.path(), &["verify"], true)?;
    let warning = String::from_utf8_lossy(&verified.stderr);
    assert!(warning.contains("Evidence only"), "{warning}");
    assert!(warning.contains("rqlens enforce"), "{warning}");
    assert_eq!(
        practice_status(
            &report(root.path(), "rust_practices.json")?,
            "rust.official.rustfmt"
        )?,
        "failed"
    );
    invoke(root.path(), &["check"], true)?;
    assert_eq!(report(root.path(), "policy_report.json")?["passed"], true);
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    let failed = report(root.path(), "policy_report.json")?;
    assert_eq!(failed["passed"], false);
    assert_eq!(
        failed["failed_policies"],
        serde_json::json!(["practice-failure"])
    );
    assert!(
        failed["practice_failures"]
            .as_array()
            .context("failures")?
            .iter()
            .any(|finding| finding["rule_id"] == "rust.official.rustfmt")
    );

    fs::write(root.path().join("src/lib.rs"), CLEAN)?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    assert_eq!(report(root.path(), "policy_report.json")?["passed"], true);
    assert_eq!(
        practice_status(
            &report(root.path(), "rust_practices.json")?,
            "rust.official.rustfmt"
        )?,
        "passed"
    );
    Ok(())
}

#[test]
fn failed_child_tests_publish_evidence_before_enforcement_fails() -> Result<()> {
    let root = fixture(
        "#[test]\nfn regression() {\n    assert!(std::hint::black_box(false));\n}\n",
        "",
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    let practices = report(root.path(), "rust_practices.json")?;
    assert_eq!(
        practice_status(&practices, "rust.official.tests")?,
        "failed"
    );
    assert_eq!(
        practice_status(&practices, "rust.official.clippy")?,
        "passed"
    );
    let policy = report(root.path(), "policy_report.json")?;
    assert_eq!(policy["passed"], false);
    assert!(
        policy["practice_failures"]
            .as_array()
            .context("failures")?
            .iter()
            .any(|finding| finding["rule_id"] == "rust.official.tests")
    );
    Ok(())
}

#[test]
fn full_enforcement_also_refreshes_practices() -> Result<()> {
    let root = fixture(CLEAN, "")?;
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["enforce", "--config"])
        .arg(root.path().join("rqlens.toml"))
        .current_dir(root.path())
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.path().join("target"))
        .output()?;
    let policy = report(root.path(), "policy_report.json")?;
    assert_eq!(output.status.success(), policy["passed"] == true);
    assert_eq!(
        policy["enabled_policies"],
        serde_json::json!([
            "partial",
            "test-failure",
            "practice-failure",
            "reliability-finding"
        ])
    );
    assert_eq!(
        practice_status(
            &report(root.path(), "rust_practices.json")?,
            "rust.official.clippy"
        )?,
        "passed"
    );
    assert!(
        root.path()
            .join("analysis/reliability_findings.json")
            .exists()
    );
    // Missing Git history or optional coverage is allowed to fail the strict gate,
    // never to skip producing practices (which `measure all` excludes).
    Ok(())
}

#[test]
fn enabled_clippy_lints_block_the_combined_workflow() -> Result<()> {
    let root = fixture(
        "pub fn length(input: &Vec<u8>) -> usize {\n    input.len()\n}\n",
        "",
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    assert_eq!(
        practice_status(
            &report(root.path(), "rust_practices.json")?,
            "rust.official.clippy"
        )?,
        "failed"
    );
    assert_eq!(report(root.path(), "policy_report.json")?["passed"], false);
    Ok(())
}

#[test]
fn practices_only_preserves_configured_source_rules_and_requires_their_evidence() -> Result<()> {
    let root = fixture(
        "pub fn read(input: Option<u8>) -> u8 {\n    input.unwrap()\n}\n",
        "[policy.rules.\"rust.reliability.unwrap\"]\nlevel = 'error'\nmax = 0\n",
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    let missing = report(root.path(), "policy_report.json")?;
    assert_eq!(missing["passed"], false);
    assert_eq!(
        missing["policy_rule_evaluations"][0]["status"],
        "incomplete"
    );
    assert_eq!(
        missing["failed_policies"],
        serde_json::json!(["configured-rules"])
    );
    assert!(
        missing["practice_failures"]
            .as_array()
            .context("failures")?
            .is_empty()
    );

    invoke(root.path(), &["measure", "reliability"], true)?;
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    let measured = report(root.path(), "policy_report.json")?;
    assert_eq!(
        measured["policy_rule_evaluations"][0]["rule_id"],
        "rust.reliability.unwrap"
    );
    assert_eq!(measured["policy_rule_evaluations"][0]["status"], "exceeded");
    assert_eq!(
        measured["failed_policies"],
        serde_json::json!(["configured-rules"])
    );
    assert!(
        measured["practice_failures"]
            .as_array()
            .context("failures")?
            .is_empty()
    );

    // Practices refresh alone must not turn stale source evidence into a pass.
    fs::write(root.path().join("src/lib.rs"), CLEAN)?;
    invoke(root.path(), &["enforce", "--practices-only"], false)?;
    let stale = report(root.path(), "policy_report.json")?;
    assert_eq!(stale["policy_rule_evaluations"][0]["status"], "incomplete");
    assert_eq!(stale["passed"], false);
    invoke(root.path(), &["measure", "reliability"], true)?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    let repaired = report(root.path(), "policy_report.json")?;
    assert_eq!(repaired["policy_rule_evaluations"][0]["status"], "passed");
    assert_eq!(repaired["passed"], true);
    Ok(())
}
