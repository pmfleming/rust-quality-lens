//! Real CLI review contracts. Every positive human declaration below is SYNTHETIC.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use project::Project;
use serde_json::{Value, json};
use std::{fs, process::Output};
use time::{Duration, OffsetDateTime};

const RULE: &str = "rust.design.required-review";

fn stamp(at: OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
fn fixture() -> Result<Project> {
    let root = Project::library(
        "review-fixture",
        "//! Fixture library.\n/// Returns the supplied count unchanged.\npub fn count(value:u8)->u8 {value}\n",
    )?;
    configure(&root, "src", "")?;
    Ok(root)
}
/// A required review of `scope`, gated at zero unmet reviews.
fn configure(root: &Project, scope: &str, extra: &str) -> Result<()> {
    root.write(
        "rqlens.toml",
        &format!(
            "source_roots=['src']\noutput_dir='analysis'\n[design_review]\nmanifest='reviews.json'\n[[design_review.requirements]]\nid='docs-contract'\ntopic='documentation-usefulness'\nsources=['{scope}']\nrequired=true\nmax_age_days=90\n[policy.rules.\"{RULE}\"]\nlevel='error'\nmax=0\n{extra}"
        ),
    )?;
    Ok(())
}
/// `rqlens <args>` run from the project, finding its configuration there.
fn invoke(root: &Project, args: &[&str], success: bool) -> Result<Output> {
    project::expect(
        project::rqlens().current_dir(root.path()).args(args),
        success,
    )
}
fn inspect(root: &Project, action: &str) -> Result<Value> {
    Ok(serde_json::from_slice(
        &invoke(root, &["design-review", action], true)?.stdout,
    )?)
}
fn write_manifest(root: &Project, value: &Value) -> Result<()> {
    root.write("reviews.json", &serde_json::to_string_pretty(value)?)?;
    Ok(())
}
fn evaluation(policy: &Value) -> Result<&Value> {
    report::evaluation(policy, RULE)
}
fn synthetic_human(root: &Project) -> Result<Value> {
    let mut draft = inspect(root, "prepare")?;
    let record = &mut draft["records"][0];
    record["decision"] = json!("accepted");
    record["reviewer"] = json!({"kind":"human","identity":"SYNTHETIC fixture human, not an actual person's approval"});
    record["rationale"] = json!(
        "SYNTHETIC fixture review: the count function's documented identity behavior matches its small source contract. The caller sees the units and limitations, and this test declaration is not a real human approval."
    );
    record["drafted_at"] = Value::Null;
    record["reviewed_at"] = json!(stamp(OffsetDateTime::now_utc() - Duration::minutes(1)));
    record["expires_at"] = json!(stamp(OffsetDateTime::now_utc() + Duration::days(1)));
    Ok(draft)
}
/// `check` passes with the review accepted; its policy report.
fn assert_met(root: &Project) -> Result<Value> {
    report::policy(&invoke(root, &["check"], true)?)
}
/// `check` fails with the required review unmet; its policy report.
fn assert_unmet(root: &Project) -> Result<Value> {
    let policy = report::policy(&invoke(root, &["check"], false)?)?;
    assert_ne!(evaluation(&policy)?["status"], "passed");
    assert_ne!(policy["design_review"]["accepted_required"], 1);
    Ok(policy)
}
/// [`assert_unmet`], because the evidence could not be evaluated.
fn assert_incomplete(root: &Project, case: &str) -> Result<()> {
    assert_eq!(
        evaluation(&assert_unmet(root)?)?["status"],
        "incomplete",
        "{case}"
    );
    Ok(())
}
fn assert_sarif(root: &Project, policy: &Value) -> Result<()> {
    invoke(root, &["sarif"], true)?;
    let analysis = root.join("analysis");
    report::assert_sarif_carries(&analysis, policy, "design_review_findings", RULE)
}
#[test]
fn pending_drafts_are_not_human_approval() -> Result<()> {
    let root = fixture()?;
    let draft = inspect(&root, "prepare")?;
    assert_eq!(draft["records"][0]["reviewer"]["kind"], "ai");
    assert_eq!(draft["records"][0]["decision"], "pending-human");
    assert!(draft["records"][0]["reviewed_at"].is_null());
    assert!(
        !root.join("reviews.json").exists(),
        "prepare must not write"
    );
    // The draft has exactly the record fields the published schema requires.
    let schema = inspect(&root, "schema")?;
    let required = &schema["$defs"]["record"]["required"];
    let mut fields = draft["records"][0]
        .as_object()
        .context("draft record")?
        .keys()
        .filter(|key| *key != "observations")
        .map(|key| json!(key))
        .collect::<Vec<_>>();
    fields.sort_by_key(Value::to_string);
    let mut required = required.as_array().context("required fields")?.clone();
    required.sort_by_key(Value::to_string);
    assert_eq!(fields, required);
    write_manifest(&root, &draft)?;
    let policy = assert_unmet(&root)?;
    assert_eq!(evaluation(&policy)?["observed"], 1);
    assert_eq!(
        evaluation(&policy)?["counting_unit"],
        "unmet-required-human-review-obligation"
    );
    assert_sarif(&root, &policy)?;
    Ok(())
}
#[test]
fn synthetic_human_declarations_are_source_bound() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(&root)?;
    write_manifest(&root, &manifest)?;
    let accepted = assert_met(&root)?;
    assert_eq!(evaluation(&accepted)?["observed"], 0);
    assert_eq!(accepted["design_review"]["identity_authenticated"], false);
    assert_sarif(&root, &accepted)?;
    manifest["records"][0]["decision"] = json!("not-applicable");
    write_manifest(&root, &manifest)?;
    assert_met(&root)?;
    root.write("src/lib.rs", "//! Changed contract.\npub fn changed() {}\n")?;
    assert_unmet(&root)?;
    Ok(())
}
/// The valid synthetic `manifest` broken in one way; `true` when that makes
/// the evidence unusable rather than an unmet review.
fn mutate(manifest: &mut Value, kind: &str) -> bool {
    let record = &mut manifest["records"][0];
    let at = |hours: i64| json!(stamp(OffsetDateTime::now_utc() + Duration::hours(hours)));
    match kind {
        "duplicate" => {
            let record = record.clone();
            if let Some(records) = manifest["records"].as_array_mut() {
                records.push(record);
            }
        }
        "algorithm" => record["binding"]["algorithm"] = json!("unknown-v9"),
        "future" => record["reviewed_at"] = at(1),
        "expired" => {
            record["reviewed_at"] = at(-48);
            record["expires_at"] = at(-24);
        }
        "ai" | "synthetic" => record["reviewer"]["kind"] = json!(kind),
        "rationale" => record["rationale"] = json!("LGTM"),
        "topic" => record["topic"] = json!("newtypes"),
        "rubric" => manifest["rubric_digest"] = json!("old-rubric"),
        "schema" => manifest["schema_version"] = json!(99),
        "missing" => manifest["records"] = json!([]),
        _ => record["expires_at"] = Value::Null,
    }
    ["duplicate", "algorithm", "rubric", "schema"].contains(&kind)
}
#[test]
fn invalid_and_unsupported_review_evidence_abstains() -> Result<()> {
    let root = fixture()?;
    let valid = synthetic_human(&root)?;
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
        let unusable = mutate(&mut manifest, kind);
        write_manifest(&root, &manifest)?;
        if unusable {
            assert_incomplete(&root, kind)?;
        } else {
            assert_unmet(&root)?;
        }
    }
    root.write("reviews.json", "not JSON")?;
    assert_incomplete(&root, "not JSON")
}
#[test]
fn additions_removals_and_requirement_changes_invalidate_binding() -> Result<()> {
    let root = fixture()?;
    write_manifest(&root, &synthetic_human(&root)?)?;
    let before = inspect(&root, "fingerprint")?;
    root.write("src/added.md", "Added source contract.")?;
    assert_ne!(before, inspect(&root, "fingerprint")?);
    assert_unmet(&root)?;
    write_manifest(&root, &synthetic_human(&root)?)?;
    fs::remove_file(root.join("src/added.md"))?;
    assert_unmet(&root)?;
    write_manifest(&root, &synthetic_human(&root)?)?;
    root.replace("rqlens.toml", "max_age_days=90", "max_age_days=30")?;
    assert_unmet(&root)?;
    Ok(())
}
#[test]
fn unsupported_empty_self_referential_and_outside_scopes_cannot_approve() -> Result<()> {
    let root = fixture()?;
    write_manifest(&root, &synthetic_human(&root)?)?;
    fs::create_dir(root.join("empty"))?;
    for scope in [
        "empty",
        "missing",
        "../outside",
        "/etc/passwd",
        "reviews.json",
        ".",
    ] {
        configure(&root, scope, "")?;
        invoke(&root, &["design-review", "prepare"], false)?;
        assert_incomplete(&root, scope)?;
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
    std::os::unix::fs::symlink(external.path(), root.join("linked"))?;
    configure(&root, "linked", "")?;
    let output = invoke(&root, &["design-review", "inspect"], true)?;
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SECRET OUTSIDE"));
    assert_unmet(&root)?;
    Ok(())
}
#[cfg(unix)]
#[test]
fn non_regular_and_oversized_review_inputs_are_bounded() -> Result<()> {
    let root = fixture()?;
    let mut fifo = std::process::Command::new("mkfifo");
    project::expect(fifo.arg(root.join("reviews.json")), true)?;
    // Under `timeout`, so that a read that blocks fails the test.
    let mut bounded = project::rqlens();
    bounded
        .current_dir(root.path())
        .args(["design-review", "inspect"]);
    let mut timeout = std::process::Command::new("timeout");
    timeout
        .arg("3")
        .arg(bounded.get_program())
        .args(bounded.get_args())
        .envs(
            bounded
                .get_envs()
                .filter_map(|(key, value)| Some((key, value?))),
        )
        .current_dir(root.path());
    let output = project::expect(&mut timeout, true)?;
    let inspection: Value = serde_json::from_slice(&output.stdout)?;
    assert!(
        inspection["unavailable"]
            .as_str()
            .is_some_and(|message| message.contains("regular file"))
    );
    fs::remove_file(root.join("reviews.json"))?;
    let file = fs::File::create(root.join("reviews.json"))?;
    file.set_len(2 * 1024 * 1024 + 1)?;
    assert_incomplete(&root, "oversized manifest")?;
    let source = fs::File::create(root.join("large.rs"))?;
    source.set_len(8 * 1024 * 1024 + 1)?;
    configure(&root, "large.rs", "")?;
    invoke(&root, &["design-review", "prepare"], false)?;
    Ok(())
}

#[test]
fn waivers_and_rule_exclusions_cannot_turn_missing_reviews_into_coverage() -> Result<()> {
    let root = fixture()?;
    let waiver = "[[policy.waivers]]\nrule_id='rust.design.required-review'\npath='src/lib.rs'\nowner='synthetic fixture owner'\nexpires='2099-01-01'\nreason='Synthetic exception cannot constitute a human review.'\n";
    configure(&root, "src", waiver)?;
    assert_unmet(&root)?;
    root.replace(
        "rqlens.toml",
        "max=0",
        "max=0\nexclude_paths=['src/lib.rs']",
    )?;
    assert_incomplete(&root, "excluded")
}
#[test]
fn review_metadata_changes_invalidate_cached_artifacts_and_duplicates_abstain() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(&root)?;
    write_manifest(&root, &manifest)?;
    invoke(&root, &["measure", "api-health"], true)?;
    let fingerprint = || -> Result<Value> {
        Ok(evidence::api_health(&root.config_path())?["input_fingerprint"].clone())
    };
    let original = fingerprint()?;
    let rationale = manifest["records"][0]["rationale"]
        .as_str()
        .context("rationale")?;
    manifest["records"][0]["rationale"] = json!(format!(
        "{rationale} Additional synthetic fixture metadata."
    ));
    write_manifest(&root, &manifest)?;
    invoke(&root, &["sarif"], false)?;
    let policy = assert_met(&root)?;
    assert_eq!(policy["artifact_status"]["api-health"]["status"], "stale");
    assert_eq!(fingerprint()?, original);
    root.append(
        "rqlens.toml",
        "\n[[design_review.requirements]]\nid='docs-contract'\ntopic='newtypes'\nsources=['src']\n",
    )?;
    assert_incomplete(&root, "duplicate requirement")
}

#[test]
fn expiry_is_rechecked_by_later_sarif_and_check_without_source_changes() -> Result<()> {
    let root = fixture()?;
    let mut manifest = synthetic_human(&root)?;
    let expiry = OffsetDateTime::now_utc() + Duration::seconds(10);
    manifest["records"][0]["expires_at"] = json!(stamp(expiry));
    write_manifest(&root, &manifest)?;
    invoke(&root, &["measure", "api-health"], true)?;
    assert_met(&root)?;
    let fingerprint = inspect(&root, "fingerprint")?;
    while OffsetDateTime::now_utc() <= expiry {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(fingerprint, inspect(&root, "fingerprint")?);
    invoke(&root, &["sarif"], true)?;
    let sarif: Value = serde_json::from_slice(&fs::read(root.join("analysis/rqlens.sarif"))?)?;
    assert_eq!(
        sarif["runs"][0]["properties"]["design_review"]["unmet_required"],
        1
    );
    assert!(!report::sarif(&root.join("analysis"), RULE)?.is_empty());
    assert_unmet(&root)?;
    Ok(())
}
