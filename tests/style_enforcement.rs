//! Real, isolated Cargo fixtures for the producer/enforcement boundary.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use project::Project;
use serde_json::{Value, json};
use std::process::Output;

const CLEAN: &str = "pub fn answer() -> u8 {\n    42\n}\n";

fn fixture(source: &str, rules: &str) -> Result<Project> {
    Project::analysed(
        "style-enforcement-fixture",
        source,
        &format!("[rust]\nidentity_resolution = 'disabled'\n{rules}"),
    )
}

fn invoke(root: &Project, arguments: &[&str], success: bool) -> Result<Output> {
    let mut command = root.command(arguments);
    command
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    project::expect(&mut command, success)
}

/// `enforce <arguments>`, which must pass or fail as `passes` says; its
/// policy report, whose verdict agrees.
fn enforce(root: &Project, arguments: &[&str], passes: bool) -> Result<Value> {
    let arguments = [&["enforce"], arguments].concat();
    let policy = report::policy(&invoke(root, &arguments, passes)?)?;
    assert_eq!(policy["passed"], passes, "{policy:#}");
    Ok(policy)
}

/// The status of the practice check for `rule` in the stored evidence.
fn practice_status(root: &Project, rule: &str) -> Result<Value> {
    let practices = evidence::practices(&root.config_path())?;
    let checks = practices["checks"].as_array().context("practice checks")?;
    let check = checks.iter().find(|check| check["rule_id"] == rule);
    Ok(check.context("requested practice check")?["status"].clone())
}

/// Whether the report's practice failures include `rule`.
fn practice_failed(policy: &Value, rule: &str) -> Result<bool> {
    let failures = policy["practice_failures"].as_array().context("failures")?;
    Ok(failures.iter().any(|finding| finding["rule_id"] == rule))
}

#[test]
fn verify_is_report_only_but_enforce_blocks_and_recovers_after_format_fix() -> Result<()> {
    let root = fixture("pub fn answer()->u8{42}\n", "")?;
    let verified = invoke(&root, &["verify"], true)?;
    let warning = String::from_utf8_lossy(&verified.stderr);
    assert!(warning.contains("Evidence only"), "{warning}");
    assert!(warning.contains("rqlens enforce"), "{warning}");
    let rustfmt = "rust.official.rustfmt";
    assert_eq!(practice_status(&root, rustfmt)?, "failed");
    assert_eq!(
        report::policy(&invoke(&root, &["check"], true)?)?["passed"],
        true
    );
    let failed = enforce(&root, &["--practices-only"], false)?;
    assert_eq!(failed["failed_policies"], json!(["practice-failure"]));
    assert!(practice_failed(&failed, rustfmt)?);

    root.write("src/lib.rs", CLEAN)?;
    enforce(&root, &["--practices-only"], true)?;
    assert_eq!(practice_status(&root, rustfmt)?, "passed");
    Ok(())
}

#[test]
fn failed_child_tests_publish_evidence_before_enforcement_fails() -> Result<()> {
    let root = fixture(
        "#[test]\nfn regression() {\n    assert!(std::hint::black_box(false));\n}\n",
        "",
    )?;
    let policy = enforce(&root, &["--practices-only"], false)?;
    assert_eq!(practice_status(&root, "rust.official.tests")?, "failed");
    assert_eq!(practice_status(&root, "rust.official.clippy")?, "passed");
    assert!(practice_failed(&policy, "rust.official.tests")?);
    Ok(())
}

#[test]
fn full_enforcement_also_refreshes_practices() -> Result<()> {
    let root = fixture(CLEAN, "")?;
    root.replace(
        "Cargo.toml",
        "[workspace]",
        "rust-version='1.95'\n[workspace]",
    )?;
    let mut command = root.command(&["enforce"]);
    command
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"));
    let output = command.output()?;
    let policy = report::policy(&output)?;
    assert_eq!(output.status.success(), policy["passed"] == true);
    assert_eq!(
        policy["enabled_policies"],
        json!([
            "partial",
            "test-failure",
            "practice-failure",
            "reliability-finding",
            "adoption",
            "limits"
        ])
    );
    assert_eq!(practice_status(&root, "rust.official.clippy")?, "passed");
    // The declared rust-version is checked against the selected packages.
    let msrv = practice_status(&root, "rust.project.msrv-compatible")?;
    assert_eq!(msrv, "passed");
    assert!(root.join("analysis/lens.db").exists());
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
    root.write(
        "src/fixture_checks.rs",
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
    assert_eq!(
        unwrap_rule(&rule_after_enforce(&root, false)?)?["status"],
        "incomplete"
    );
    invoke(&root, &["measure", "reliability"], true)?;
    assert_eq!(
        unwrap_rule(&rule_after_enforce(&root, false)?)?["status"],
        "exceeded"
    );
    // Practices refresh alone must not turn stale source evidence into a pass.
    root.write("src/lib.rs", &format!("{CLEAN}{TEST_MODULE}"))?;
    assert_eq!(
        unwrap_rule(&rule_after_enforce(&root, false)?)?["status"],
        "incomplete"
    );
    invoke(&root, &["measure", "reliability"], true)?;
    let repaired = rule_after_enforce(&root, true)?;
    assert_eq!(unwrap_rule(&repaired)?["status"], "passed");
    assert_eq!(unwrap_rule(&repaired)?["observed"], 0);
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

fn unwrap_rule(report: &Value) -> Result<&Value> {
    report::evaluation(report, "rust.reliability.unwrap")
}

/// `enforce --practices-only`, expected to pass or fail; its report. A
/// failure must come from the configured unwrap rule alone.
fn rule_after_enforce(root: &Project, passes: bool) -> Result<Value> {
    let report = enforce(root, &["--practices-only"], passes)?;
    unwrap_rule(&report)?;
    let failed = if passes {
        json!([])
    } else {
        json!(["configured-rules"])
    };
    assert_eq!(report["failed_policies"], failed, "{report:#}");
    let practice_failures = report["practice_failures"].as_array();
    assert!(practice_failures.is_some_and(Vec::is_empty));
    Ok(report)
}
