//! Real CLI review contracts. Every positive human declaration below is SYNTHETIC.
use anyhow::{Context, Result};
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    thread,
    time::Duration as Wait,
};
use tempfile::TempDir;
const RULE: &str = "rust.design.required-review";
fn fixture() -> Result<TempDir> {
    let root = tempfile::Builder::new()
        .prefix("rqlens-design-review-")
        .tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("src/lib.rs"),
        "//! Fixture library.\n/// Returns the supplied count unchanged.\npub fn count(value:u8)->u8 {value}\n",
    )?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='review-fixture'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    configure(root.path(), "src", true, true, 0, "")?;
    Ok(root)
}
fn configure(
    root: &Path,
    scope: &str,
    required: bool,
    gate: bool,
    maximum: usize,
    extra: &str,
) -> Result<()> {
    let policy = if gate {
        format!("[policy.rules.\"{RULE}\"]\nlevel='error'\nmax={maximum}\n")
    } else {
        String::new()
    };
    fs::write(
        root.join("rqlens.toml"),
        format!(
            "source_roots=['src']\noutput_dir='analysis'\n[design_review]\nmanifest='reviews.json'\n[[design_review.requirements]]\nid='docs-contract'\ntopic='documentation-usefulness'\nsources=['{scope}']\nrequired={required}\nmax_age_days=90\n{policy}{extra}"
        ),
    )?;
    Ok(())
}
fn invoke(root: &Path, args: &[&str], success: bool) -> Result<Output> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .current_dir(root)
        .args(args)
        .output()?;
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
fn inspect(root: &Path, action: &str) -> Result<Value> {
    Ok(serde_json::from_slice(
        &invoke(root, &["design-review", action], true)?.stdout,
    )?)
}
fn write_manifest(root: &Path, value: &Value) -> Result<()> {
    fs::write(root.join("reviews.json"), serde_json::to_vec_pretty(value)?)?;
    Ok(())
}
fn report(root: &Path, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(name),
    )?)?)
}
fn evaluation(policy: &Value) -> Result<&Value> {
    policy["policy_rule_evaluations"]
        .as_array()
        .context("evaluations")?
        .iter()
        .find(|row| row["rule_id"] == RULE)
        .context("review evaluation")
}
fn synthetic_human(root: &Path) -> Result<Value> {
    let mut draft = inspect(root, "prepare")?;
    let record = &mut draft["records"][0];
    record["decision"] = json!("accepted");
    record["reviewer"] = json!({"kind":"human","identity":"SYNTHETIC fixture human, not an actual person's approval"});
    record["rationale"] = json!(
        "SYNTHETIC fixture review: the count function's documented identity behavior matches its small source contract. The caller sees the units and limitations, and this test declaration is not a real human approval."
    );
    record["drafted_at"] = Value::Null;
    record["reviewed_at"] = json!((Utc::now() - Duration::minutes(1)).to_rfc3339());
    record["expires_at"] = json!((Utc::now() + Duration::days(1)).to_rfc3339());
    Ok(draft)
}
fn assert_unmet(root: &Path) -> Result<Value> {
    invoke(root, &["check"], false)?;
    let policy = report(root, "policy_report.json")?;
    assert_ne!(evaluation(&policy)?["status"], "passed");
    assert_ne!(policy["design_review"]["accepted_required"], 1);
    Ok(policy)
}
fn assert_sarif(root: &Path, policy: &Value) -> Result<()> {
    invoke(root, &["sarif"], true)?;
    let sarif = report(root, "rqlens.sarif")?;
    let results = sarif["runs"][0]["results"].as_array().context("results")?;
    let findings = policy["design_review_findings"]
        .as_array()
        .context("findings")?;
    assert_eq!(
        results.iter().filter(|row| row["ruleId"] == RULE).count(),
        findings.len()
    );
    for finding in findings {
        assert!(
            results
                .iter()
                .any(|row| row["properties"]["rqlens_finding"] == *finding)
        );
    }
    Ok(())
}
#[test]
fn pending_drafts_are_not_human_approval() -> Result<()> {
    let root = fixture()?;
    let draft = inspect(root.path(), "prepare")?;
    assert_eq!(draft["records"][0]["reviewer"]["kind"], "ai");
    assert_eq!(draft["records"][0]["decision"], "pending-human");
    assert!(draft["records"][0]["reviewed_at"].is_null());
    assert!(
        !root.path().join("reviews.json").exists(),
        "prepare must not write"
    );
    write_manifest(root.path(), &draft)?;
    let policy = assert_unmet(root.path())?;
    assert_eq!(evaluation(&policy)?["observed"], 1);
    assert_eq!(
        evaluation(&policy)?["counting_unit"],
        "unmet-required-human-review-obligation"
    );
    assert_sarif(root.path(), &policy)?;
    Ok(())
}
#[test]
fn synthetic_human_declarations_are_source_bound() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(root.path())?;
    write_manifest(root.path(), &manifest)?;
    invoke(root.path(), &["check"], true)?;
    let accepted = report(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&accepted)?["observed"], 0);
    assert_eq!(accepted["design_review"]["identity_authenticated"], false);
    assert_sarif(root.path(), &accepted)?;
    manifest["records"][0]["decision"] = json!("not-applicable");
    write_manifest(root.path(), &manifest)?;
    invoke(root.path(), &["check"], true)?;
    fs::write(
        root.path().join("src/lib.rs"),
        "//! Changed contract.\npub fn changed() {}\n",
    )?;
    assert_unmet(root.path())?;
    Ok(())
}
fn mutate(manifest: &mut Value, kind: &str) {
    match kind {
        "duplicate" => {
            let record = manifest["records"][0].clone();
            if let Some(records) = manifest["records"].as_array_mut() {
                records.push(record);
            }
        }
        "algorithm" => manifest["records"][0]["binding"]["algorithm"] = json!("unknown-v9"),
        "future" => {
            manifest["records"][0]["reviewed_at"] =
                json!((Utc::now() + Duration::hours(1)).to_rfc3339())
        }
        "expired" => {
            manifest["records"][0]["reviewed_at"] =
                json!((Utc::now() - Duration::days(2)).to_rfc3339());
            manifest["records"][0]["expires_at"] =
                json!((Utc::now() - Duration::days(1)).to_rfc3339());
        }
        "ai" => manifest["records"][0]["reviewer"]["kind"] = json!("ai"),
        "synthetic" => manifest["records"][0]["reviewer"]["kind"] = json!("synthetic"),
        "rationale" => manifest["records"][0]["rationale"] = json!("LGTM"),
        "topic" => manifest["records"][0]["topic"] = json!("newtypes"),
        "rubric" => manifest["rubric_digest"] = json!("old-rubric"),
        "schema" => manifest["schema_version"] = json!(99),
        "missing" => manifest["records"] = json!([]),
        _ => manifest["records"][0]["expires_at"] = Value::Null,
    }
}
#[test]
fn invalid_and_unsupported_review_evidence_abstains() -> Result<()> {
    let root = fixture()?;
    let valid = synthetic_human(root.path())?;
    for kind in [
        "duplicate",
        "algorithm",
        "future",
        "expired",
        "ai",
        "synthetic",
        "rationale",
        "topic",
        "rubric",
        "schema",
        "missing",
        "expiry",
    ] {
        let mut manifest = valid.clone();
        mutate(&mut manifest, kind);
        write_manifest(root.path(), &manifest)?;
        let policy = assert_unmet(root.path())?;
        if ["duplicate", "algorithm", "rubric", "schema"].contains(&kind) {
            assert_eq!(evaluation(&policy)?["status"], "incomplete", "{kind}");
        }
    }
    fs::write(root.path().join("reviews.json"), "not JSON")?;
    assert_eq!(
        evaluation(&assert_unmet(root.path())?)?["status"],
        "incomplete"
    );
    Ok(())
}
#[test]
fn additions_removals_and_requirement_changes_invalidate_binding() -> Result<()> {
    let root = fixture()?;
    write_manifest(root.path(), &synthetic_human(root.path())?)?;
    let before = inspect(root.path(), "fingerprint")?;
    fs::write(root.path().join("src/added.md"), "Added source contract.")?;
    assert_ne!(before, inspect(root.path(), "fingerprint")?);
    assert_unmet(root.path())?;
    write_manifest(root.path(), &synthetic_human(root.path())?)?;
    fs::remove_file(root.path().join("src/added.md"))?;
    assert_unmet(root.path())?;
    write_manifest(root.path(), &synthetic_human(root.path())?)?;
    let config = root.path().join("rqlens.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)?.replace("max_age_days=90", "max_age_days=30"),
    )?;
    assert_unmet(root.path())?;
    Ok(())
}
#[test]
fn optional_disabled_and_explicit_debt_limits_do_not_claim_approval() -> Result<()> {
    let root = fixture()?;
    configure(root.path(), "src", false, false, 0, "")?;
    invoke(root.path(), &["check"], true)?;
    assert_eq!(
        report(root.path(), "policy_report.json")?["design_review_findings"],
        json!([])
    );
    configure(root.path(), "src", true, true, 1, "")?;
    invoke(root.path(), &["check"], true)?;
    let debt = report(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&debt)?["observed"], 1);
    assert_eq!(debt["design_review"]["accepted_required"], 0);
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src']\noutput_dir='analysis'\n",
    )?;
    invoke(root.path(), &["check"], true)?;
    assert_eq!(
        report(root.path(), "policy_report.json")?["design_review"]["status"],
        "disabled"
    );
    Ok(())
}
#[test]
fn unsupported_empty_self_referential_and_outside_scopes_cannot_approve() -> Result<()> {
    let root = fixture()?;
    write_manifest(root.path(), &synthetic_human(root.path())?)?;
    fs::create_dir(root.path().join("empty"))?;
    for scope in [
        "empty",
        "missing",
        "../outside",
        "/etc/passwd",
        "reviews.json",
        ".",
    ] {
        configure(root.path(), scope, true, true, 0, "")?;
        invoke(root.path(), &["design-review", "prepare"], false)?;
        assert_eq!(
            evaluation(&assert_unmet(root.path())?)?["status"],
            "incomplete",
            "{scope}"
        );
    }
    Ok(())
}
#[cfg(unix)]
#[test]
fn symlink_scopes_are_not_followed() -> Result<()> {
    let root = fixture()?;
    let external = tempfile::tempdir()?;
    fs::write(
        external.path().join("secret.rs"),
        "SECRET OUTSIDE REVIEW ROOT",
    )?;
    std::os::unix::fs::symlink(external.path(), root.path().join("linked"))?;
    configure(root.path(), "linked", true, true, 0, "")?;
    let output = invoke(root.path(), &["design-review", "inspect"], true)?;
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SECRET OUTSIDE"));
    assert_unmet(root.path())?;
    Ok(())
}
#[cfg(unix)]
#[test]
fn non_regular_and_oversized_review_inputs_are_bounded() -> Result<()> {
    let root = fixture()?;
    assert!(
        Command::new("mkfifo")
            .arg(root.path().join("reviews.json"))
            .status()?
            .success()
    );
    let output = Command::new("timeout")
        .args([
            "3",
            env!("CARGO_BIN_EXE_rqlens"),
            "design-review",
            "inspect",
        ])
        .current_dir(root.path())
        .output()?;
    assert!(
        output.status.success(),
        "FIFO inspection must return before its deadline"
    );
    let inspection: Value = serde_json::from_slice(&output.stdout)?;
    assert!(
        inspection["unavailable"]
            .as_str()
            .is_some_and(|message| message.contains("regular file"))
    );
    fs::remove_file(root.path().join("reviews.json"))?;
    let file = fs::File::create(root.path().join("reviews.json"))?;
    file.set_len(2 * 1024 * 1024 + 1)?;
    assert_eq!(
        evaluation(&assert_unmet(root.path())?)?["status"],
        "incomplete"
    );
    let source = fs::File::create(root.path().join("large.rs"))?;
    source.set_len(8 * 1024 * 1024 + 1)?;
    configure(root.path(), "large.rs", true, true, 0, "")?;
    invoke(root.path(), &["design-review", "prepare"], false)?;
    Ok(())
}

#[test]
fn readonly_preparation_works_without_tools_or_manifest_writes() -> Result<()> {
    let root = fixture()?;
    for action in ["schema", "rubric", "fingerprint", "prepare", "inspect"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
            .current_dir(root.path())
            .args(["design-review", action])
            .env("PATH", "")
            .output()?;
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout)?;
    }
    assert!(!root.path().join("Cargo.lock").exists());
    assert!(!root.path().join("reviews.json").exists());
    Ok(())
}
#[test]
fn waivers_and_rule_exclusions_cannot_turn_missing_reviews_into_coverage() -> Result<()> {
    let root = fixture()?;
    let waiver = "[[policy.waivers]]\nrule_id='rust.design.required-review'\npath='src/lib.rs'\nowner='synthetic fixture owner'\nexpires='2099-01-01'\nreason='Synthetic exception cannot constitute a human review.'\n";
    configure(root.path(), "src", true, true, 0, waiver)?;
    assert_unmet(root.path())?;
    let config = root.path().join("rqlens.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)?.replace("max=0", "max=0\nexclude_paths=['src/lib.rs']"),
    )?;
    assert_eq!(
        evaluation(&assert_unmet(root.path())?)?["status"],
        "incomplete"
    );
    Ok(())
}
#[test]
fn review_metadata_changes_invalidate_cached_artifacts_and_duplicates_abstain() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(root.path())?;
    write_manifest(root.path(), &manifest)?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    let original = report(root.path(), "api_health.json")?["input_fingerprint"].clone();
    manifest["records"][0]["rationale"] = json!(format!(
        "{} Additional synthetic fixture metadata.",
        manifest["records"][0]["rationale"]
            .as_str()
            .context("rationale")?
    ));
    write_manifest(root.path(), &manifest)?;
    invoke(root.path(), &["sarif"], false)?;
    invoke(root.path(), &["check"], true)?;
    assert_eq!(
        report(root.path(), "policy_report.json")?["artifact_status"]["api_health.json"]["status"],
        "stale"
    );
    assert_eq!(
        report(root.path(), "api_health.json")?["input_fingerprint"],
        original
    );
    let config = root.path().join("rqlens.toml");
    let extra =
        "\n[[design_review.requirements]]\nid='docs-contract'\ntopic='newtypes'\nsources=['src']\n";
    fs::write(&config, format!("{}{extra}", fs::read_to_string(&config)?))?;
    assert_eq!(
        evaluation(&assert_unmet(root.path())?)?["status"],
        "incomplete"
    );
    Ok(())
}

#[test]
fn expiry_is_rechecked_by_later_sarif_and_check_without_source_changes() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(root.path())?;
    let expiry = Utc::now() + Duration::seconds(10);
    manifest["records"][0]["expires_at"] = json!(expiry.to_rfc3339());
    write_manifest(root.path(), &manifest)?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], true)?;
    let fingerprint = inspect(root.path(), "fingerprint")?;
    while Utc::now() <= expiry {
        thread::sleep(Wait::from_millis(100));
    }
    assert_eq!(fingerprint, inspect(root.path(), "fingerprint")?);
    invoke(root.path(), &["sarif"], true)?;
    let sarif = report(root.path(), "rqlens.sarif")?;
    assert_eq!(
        sarif["runs"][0]["properties"]["design_review"]["unmet_required"],
        1
    );
    assert!(
        sarif["runs"][0]["results"]
            .as_array()
            .context("results")?
            .iter()
            .any(|row| row["ruleId"] == RULE)
    );
    assert_unmet(root.path())?;
    Ok(())
}
