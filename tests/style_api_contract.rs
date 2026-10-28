//! Independent native API policy scope, count-unit and reporter contracts.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const RULE: &str = "rust.api.public-docs";
const UNIT: &str = "source-file-with-missing-authored-public-documentation";

fn fixture(source: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("api"))?;
    fs::write(root.path().join("api/entry.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='api-policy-contract'\nversion='0.0.0'\nedition='2024'\n[lib]\npath='api/entry.rs'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots=['api']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[policy.rules.\"{RULE}\"]\nlevel='error'\nmax=0\n"
        ),
    )?;
    Ok(root)
}

fn run(root: &Path, args: &[&str], success: bool) -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .output()?;
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn document(root: &Path, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(name),
    )?)?)
}

fn evaluation(root: &Path) -> Result<Value> {
    let report = document(root, "policy_report.json")?;
    Ok(report["policy_rule_evaluations"]
        .as_array()
        .context("rule evaluations")?
        .iter()
        .find(|row| row["rule_id"] == RULE)
        .context("native docs evaluation")?
        .clone())
}

#[test]
fn custom_cargo_root_and_file_count_unit_agree_across_policy_and_sarif() -> Result<()> {
    let root = fixture("pub fn first() {}\npub fn second() {}\n")?;
    run(root.path(), &["measure", "api-health"], true)?;
    run(root.path(), &["check"], false)?;
    let evaluated = evaluation(root.path())?;
    assert_eq!(evaluated["status"], "exceeded");
    assert_eq!(
        evaluated["observed"], 1,
        "this rule counts files, not individual missing items"
    );
    let coverage = document(root.path(), "api_health.json")?;
    let file = &coverage["api_policy_coverage"]["files"][0];
    assert_eq!(file["is_crate_root"], true);
    assert_eq!(file["missing_public_item_count"], 2);
    assert_eq!(file["missing_crate_documentation"], true);
    run(root.path(), &["sarif"], true)?;
    let sarif = document(root.path(), "rqlens.sarif")?;
    let findings = sarif["runs"][0]["results"]
        .as_array()
        .context("SARIF results")?
        .iter()
        .filter(|row| row["ruleId"] == RULE)
        .collect::<Vec<_>>();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0]["properties"]["rqlens_finding"];
    assert_eq!(finding["counting_unit"], UNIT);
    assert_eq!(finding["missing_public_item_count"], 2);
    assert_eq!(finding["missing_crate_documentation"], true);
    assert!(
        finding.get("line").is_none_or(Value::is_null),
        "aggregate file evidence must not invent an item location"
    );
    fs::write(
        root.path().join("api/entry.rs"),
        "//! The actual custom Cargo root.\n/// First operation.\npub fn first() {}\n/// Second operation.\npub fn second() {}\n",
    )?;
    run(root.path(), &["measure", "api-health"], true)?;
    run(root.path(), &["check"], true)?;
    assert_eq!(evaluation(root.path())?["observed"], 0);
    Ok(())
}

#[test]
fn hidden_and_test_only_out_of_line_generated_scope_is_not_a_production_obligation() -> Result<()> {
    let root = fixture(
        "//! Public crate.\n#[cfg(test)]\nmod tests;\n#[doc(hidden)]\npub mod hidden;\n/// The production API.\npub fn visible() {}\n",
    )?;
    for file in ["tests.rs", "hidden.rs"] {
        fs::write(
            root.path().join("api").join(file),
            "create_api!();\npub fn not_a_production_documentation_obligation() {}\n",
        )?;
    }
    run(root.path(), &["measure", "api-health"], true)?;
    run(root.path(), &["check"], true)?;
    let evaluated = evaluation(root.path())?;
    assert_eq!(evaluated["evaluation_complete"], true);
    assert_eq!(evaluated["observed"], 0);
    Ok(())
}

#[test]
fn compiler_rule_absence_requires_enabled_successful_compilation() -> Result<()> {
    const DEBUG_RULE: &str = "rust.api.public-debug";
    for (profile, body) in [
        (
            None,
            "//! Crate.\n/// Token.\n#[derive(Debug)]\npub struct Token;\n",
        ),
        (
            Some("library-v1"),
            "//! Crate.\n/// Token.\n#[derive(Debug)]\npub struct Token;\nfn broken() { unknown_name(); }\n",
        ),
    ] {
        let root = fixture(body)?;
        let config_path = root.path().join("rqlens.toml");
        let mut config = fs::read_to_string(&config_path)?.replace(RULE, DEBUG_RULE);
        config.push_str("\n[verification]\ntimeout_seconds=30\n");
        if let Some(id) = profile {
            config.push_str(&format!("lint_profile={id:?}\n"));
        }
        fs::write(config_path, config)?;
        run(root.path(), &["verify"], true)?;
        run(root.path(), &["check"], false)?;
        let policy = document(root.path(), "policy_report.json")?;
        let evaluated = policy["policy_rule_evaluations"]
            .as_array()
            .context("compiled rule evaluations")?
            .iter()
            .find(|row| row["rule_id"] == DEBUG_RULE)
            .context("Debug evaluation")?;
        assert_eq!(evaluated["status"], "incomplete");
        assert_eq!(evaluated["observed"], Value::Null);
        assert_eq!(evaluated["observed_findings"], 0);
    }
    Ok(())
}

#[test]
fn shared_source_cannot_be_excluded_by_only_one_hidden_or_test_mount() -> Result<()> {
    for excluded_mount in ["#[doc(hidden)]", "#[cfg(test)]"] {
        let root = fixture(&format!(
            "//! Public crate.\n{excluded_mount}\n#[path=\"shared.rs\"]\nmod excluded;\n/// Visible production API.\n#[path=\"shared.rs\"]\npub mod exposed;\n"
        ))?;
        fs::write(
            root.path().join("api/shared.rs"),
            "pub fn undocumented() {}\n",
        )?;
        run(root.path(), &["measure", "api-health"], true)?;
        run(root.path(), &["check"], false)?;
        let evaluated = evaluation(root.path())?;
        assert!(
            matches!(
                evaluated["status"].as_str(),
                Some("incomplete" | "exceeded")
            ),
            "one excluded mount cannot hide the same file's production obligation: {evaluated}"
        );
    }
    Ok(())
}

#[test]
fn incomplete_manifest_target_fallback_cannot_certify_a_custom_crate_root() -> Result<()> {
    let root = fixture(
        "/// A documented item, but the actual crate root has no docs.\npub fn known() {}\n",
    )?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/main.rs"), "fn main() {}\n")?;
    let manifest = root.path().join("Cargo.toml");
    let original = fs::read_to_string(&manifest)?;
    fs::write(
        manifest,
        format!("{original}\n[dependencies]\nunavailable={{path='absent-dependency'}}\n"),
    )?;
    run(root.path(), &["measure", "api-health"], true)?;
    run(root.path(), &["check"], false)?;
    let evaluated = evaluation(root.path())?;
    assert_eq!(
        evaluated["status"], "incomplete",
        "partial manifest target discovery must not misclassify the custom root as an ordinary documented module"
    );
    assert_eq!(evaluated["observed"], Value::Null);
    Ok(())
}

#[test]
fn unknown_production_generation_never_becomes_a_documentation_zero() -> Result<()> {
    let root = fixture("//! Public crate.\n/// Known API.\npub fn known() {}\ncreate_api!();\n")?;
    run(root.path(), &["measure", "api-health"], true)?;
    run(root.path(), &["check"], false)?;
    let evaluated = evaluation(root.path())?;
    assert_eq!(evaluated["status"], "incomplete");
    assert_eq!(evaluated["observed"], Value::Null);
    Ok(())
}
