//! Real, isolated Cargo fixtures for the producer/enforcement boundary.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
mod report;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const CLEAN: &str = "pub fn answer() -> u8 {\n    42\n}\n";

fn fixture(source: &str, rules: &str) -> Result<project::Project> {
    project::Project::analysed(
        "style-enforcement-fixture",
        source,
        &format!(
            "[rust]\nidentity_resolution = 'disabled'\n[verification]\ntimeout_seconds = 30\n{rules}"
        ),
    )
}

fn invoke(root: &Path, arguments: &[&str], success: bool) -> Result<Output> {
    let output = project::command(root, arguments)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    report::keep(&root.join("analysis"), arguments, &output.stdout);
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
    if file == "rust_practices.json" {
        return Ok(serde_json::json!({"data": evidence::practices(&root.join("rqlens.toml"))?}));
    }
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
        .env("RQLENS_RUNS_DB", "off")
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .args(["enforce", "--config"])
        .arg(root.path().join("rqlens.toml"))
        .current_dir(root.path())
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.path().join("target"))
        .output()?;
    report::keep(&root.path().join("analysis"), &["enforce"], &output.stdout);
    let policy = report(root.path(), "policy_report.json")?;
    assert_eq!(output.status.success(), policy["passed"] == true);
    assert_eq!(
        policy["enabled_policies"],
        serde_json::json!([
            "partial",
            "test-failure",
            "practice-failure",
            "reliability-finding",
            "adoption",
            "limits"
        ])
    );
    assert_eq!(
        practice_status(
            &report(root.path(), "rust_practices.json")?,
            "rust.official.clippy"
        )?,
        "passed"
    );
    assert!(root.path().join("analysis/lens.db").exists());
    // Missing Git history or optional coverage is allowed to fail the strict gate,
    // never to skip producing practices (which `measure all` excludes).
    Ok(())
}

#[test]
fn practices_only_preserves_configured_source_rules_and_requires_their_evidence() -> Result<()> {
    const TEST_MODULE: &str = "#[cfg(test)]\nmod fixture_checks;\n";
    let root = fixture(
        &format!("pub fn read(input: Option<u8>) -> u8 {{\n    input.unwrap()\n}}\n{TEST_MODULE}"),
        "[policy.rules.\"rust.reliability.unwrap\"]\nlevel = 'error'\nmax = 0\n",
    )?;
    fs::write(
        root.path().join("src/fixture_checks.rs"),
        r#"#[test]
fn reads_fixture() -> Result<(), &'static str> {
    let fixture = std::hint::black_box(Some(42));
    if fixture.unwrap() == 42 {
        Ok(())
    } else {
        Err("unexpected fixture value")
    }
}
"#,
    )?;
    // Unmeasured, then measured with the unwrap: only the rule fails.
    assert_eq!(rule_after_enforce(root.path(), false)?, "incomplete");
    invoke(root.path(), &["measure", "reliability"], true)?;
    assert_eq!(rule_after_enforce(root.path(), false)?, "exceeded");
    // Practices refresh alone must not turn stale source evidence into a pass.
    fs::write(
        root.path().join("src/lib.rs"),
        format!("{CLEAN}{TEST_MODULE}"),
    )?;
    assert_eq!(rule_after_enforce(root.path(), false)?, "incomplete");
    invoke(root.path(), &["measure", "reliability"], true)?;
    assert_eq!(rule_after_enforce(root.path(), true)?, "passed");
    let repaired = report(root.path(), "policy_report.json")?;
    assert_eq!(repaired["policy_rule_evaluations"][0]["observed"], 0);
    // The test module's unwrap stays visible, outside the rule's scope.
    let out_of_scope = repaired["reliability_out_of_scope"]
        .as_array()
        .context("out-of-scope reliability findings")?;
    assert!(
        out_of_scope
            .iter()
            .any(|finding| finding["rule_id"] == "rust.reliability.unwrap"
                && finding["path"] == "src/fixture_checks.rs")
    );
    Ok(())
}

/// `enforce --practices-only`, expected to pass or fail, and the status of the
/// configured unwrap rule. A failure must come from that rule alone.
fn rule_after_enforce(root: &Path, passes: bool) -> Result<String> {
    invoke(root, &["enforce", "--practices-only"], passes)?;
    let report = report(root, "policy_report.json")?;
    let evaluation = &report["policy_rule_evaluations"][0];
    assert_eq!(evaluation["rule_id"], "rust.reliability.unwrap");
    assert_eq!(report["passed"], passes);
    let failed = if passes {
        json!([])
    } else {
        json!(["configured-rules"])
    };
    assert_eq!(report["failed_policies"], failed, "{report:#}");
    let practice_failures = report["practice_failures"].as_array();
    assert!(practice_failures.is_some_and(Vec::is_empty));
    Ok(evaluation["status"]
        .as_str()
        .unwrap_or_default()
        .to_string())
}
