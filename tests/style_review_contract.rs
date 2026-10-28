//! Independent live review gates. All accepted identities below are synthetic fixtures.
use anyhow::{Context, Result};
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, thread};

const RULE: &str = "rust.design.required-review";
fn fixture() -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("src/lib.rs"),
        "//! Synthetic contract fixture.\n/// Returns the fixed probe value.\npub fn value() -> u8 { 1 }\n",
    )?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='review-contract'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[design_review]\nmanifest='reviews.json'\n[[design_review.requirements]]\nid='docs-contract'\ntopic='documentation-usefulness'\nsources=['src']\nrequired=true\nmax_age_days=30\n[policy.rules.\"{RULE}\"]\nlevel='error'\nmax=0\n"
        ),
    )?;
    Ok(root)
}
fn run(root: &Path, args: &[&str], success: bool) -> Result<Vec<u8>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    assert_eq!(
        out.status.success(),
        success,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}
fn prepare(root: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&run(
        root,
        &["design-review", "prepare"],
        true,
    )?)?)
}
fn save(root: &Path, value: &Value) -> Result<()> {
    fs::write(root.join("reviews.json"), serde_json::to_vec_pretty(value)?)?;
    Ok(())
}
fn accept_fixture(value: &mut Value, lifetime: Duration) {
    let now = Utc::now();
    let record = &mut value["records"][0];
    record["decision"] = json!("accepted");
    record["reviewer"] = json!({"kind":"human","identity":"synthetic integration-fixture reviewer; not a real project approval"});
    record["rationale"] = json!(
        "Synthetic test decision only: this small fixture documents its fixed return value and has no additional operations requiring explanation. No real person or project approval is represented by this fixture."
    );
    record["reviewed_at"] = json!(now.to_rfc3339());
    record["expires_at"] = json!((now + lifetime).to_rfc3339());
}
fn evaluation(root: &Path) -> Result<Value> {
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("analysis/policy_report.json"))?)?;
    Ok(report["policy_rule_evaluations"]
        .as_array()
        .context("evaluations")?
        .iter()
        .find(|row| row["rule_id"] == RULE)
        .context("required-review rule")?
        .clone())
}
fn sarif_count(root: &Path) -> Result<usize> {
    run(root, &["sarif"], true)?;
    let report: Value = serde_json::from_slice(&fs::read(root.join("analysis/rqlens.sarif"))?)?;
    Ok(report["runs"][0]["results"]
        .as_array()
        .context("SARIF results")?
        .iter()
        .filter(|row| row["ruleId"] == RULE)
        .count())
}

#[test]
fn automatic_draft_never_approves_and_source_addition_invalidates_review() -> Result<()> {
    let root = fixture()?;
    let mut manifest = prepare(root.path())?;
    assert_eq!(manifest["records"][0]["reviewer"]["kind"], "ai");
    assert_eq!(manifest["records"][0]["decision"], "pending-human");
    save(root.path(), &manifest)?;
    run(root.path(), &["check"], false)?;
    assert_eq!(evaluation(root.path())?["observed"], 1);
    assert_eq!(sarif_count(root.path())?, 1);
    accept_fixture(&mut manifest, Duration::days(1));
    save(root.path(), &manifest)?;
    run(root.path(), &["check"], true)?;
    assert_eq!(sarif_count(root.path())?, 0);
    fs::write(
        root.path().join("src/new.rs"),
        "pub struct NewUnreviewedApi;\n",
    )?;
    run(root.path(), &["check"], false)?;
    assert_eq!(evaluation(root.path())?["observed"], 1);
    assert_eq!(sarif_count(root.path())?, 1);
    Ok(())
}

#[test]
fn declared_ai_acceptance_and_removed_records_do_not_satisfy_requirements() -> Result<()> {
    let root = fixture()?;
    let mut manifest = prepare(root.path())?;
    accept_fixture(&mut manifest, Duration::days(1));
    manifest["records"][0]["reviewer"]["kind"] = json!("ai");
    save(root.path(), &manifest)?;
    run(root.path(), &["check"], false)?;
    assert_eq!(evaluation(root.path())?["observed"], 1);
    manifest["records"] = json!([]);
    save(root.path(), &manifest)?;
    run(root.path(), &["check"], false)?;
    assert_eq!(evaluation(root.path())?["observed"], 1);
    Ok(())
}

#[test]
fn expiry_is_rechecked_without_any_manifest_or_source_change() -> Result<()> {
    let root = fixture()?;
    let mut manifest = prepare(root.path())?;
    accept_fixture(&mut manifest, Duration::seconds(15));
    save(root.path(), &manifest)?;
    run(root.path(), &["check"], true)?;
    let bytes = fs::read(root.path().join("reviews.json"))?;
    let expiry = chrono::DateTime::parse_from_rfc3339(
        manifest["records"][0]["expires_at"]
            .as_str()
            .context("expiry")?,
    )?;
    if let Ok(delay) =
        (expiry.with_timezone(&Utc) - Utc::now() + Duration::milliseconds(100)).to_std()
    {
        thread::sleep(delay);
    }
    assert_eq!(fs::read(root.path().join("reviews.json"))?, bytes);
    run(root.path(), &["check"], false)?;
    assert_eq!(evaluation(root.path())?["observed"], 1);
    assert_eq!(sarif_count(root.path())?, 1);
    Ok(())
}
