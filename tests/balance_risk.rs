//! Real CLI contracts for advisory balance signals, unknowns and artifact freshness.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn config(receiver: &str, baseline: usize) -> String {
    format!(
        "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[[balance_risk.pairs]]\nid='scopes'\npath='src/lib.rs'\nreceiver='{receiver}'\nenter='enter'\nleave='leave'\nbaseline_manual_sites={baseline}\n"
    )
}
fn fixture(source: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='balance-probe'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(root.path().join("rqlens.toml"), config("s", 1))?;
    Ok(root)
}
fn run(root: &Path, args: &[&str], success: bool) -> Result<()> {
    let out = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .args(["--config", "rqlens.toml"])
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
    Ok(())
}
fn read(root: &Path, file: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
}
fn measure(root: &Path) -> Result<Value> {
    run(root, &["measure", "balance-risk"], true)?;
    read(root, "balance_risk.json")
}

#[test]
fn cli_reports_real_locations_growth_sarif_and_rejects_stale_evidence() -> Result<()> {
    let root = fixture(
        "struct Scopes; impl Scopes { fn enter(&mut self) {} fn leave(&mut self) {} }\nfn first(s: &mut Scopes, flag: bool) {\n s.enter();\n if flag { return; }\n s.leave();\n}\nfn second(s: &mut Scopes) { s.enter(); s.leave(); }\n",
    )?;
    let report = measure(root.path())?;
    assert_eq!(report["schema_version"], 3);
    assert_eq!(report["data"]["summary"]["manual_sites"], 2);
    assert_eq!(
        report["data"]["summary"]["potential_imbalance_locations"],
        1
    );
    assert_eq!(report["data"]["pairs"][0]["manual_sites_increase"], 1);
    let findings = report["data"]["findings"].as_array().context("findings")?;
    let leak = findings
        .iter()
        .find(|r| r["rule_id"] == "rust.balance.potential-imbalance")
        .context("leak")?;
    assert_eq!(leak["line"], 4);
    assert_eq!(leak["unmatched_entries"][0]["line"], 3);
    assert!(leak["id"].is_string());
    run(root.path(), &["sarif"], true)?;
    let sarif = read(root.path(), "rqlens.sarif")?;
    let results = sarif["runs"][0]["results"].as_array().context("results")?;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|row| row["level"] == "warning"));
    assert!(results.iter().any(|row| row["ruleId"] == leak["rule_id"]
        && row["locations"][0]["physicalLocation"]["region"]["startLine"] == 4));
    // Report publication succeeds for warnings; no automatic blocking contract.
    run(root.path(), &["check"], true)?;
    fs::write(root.path().join("rqlens.toml"), config("s", 2))?;
    run(root.path(), &["sarif"], false)?;
    let updated = measure(root.path())?;
    assert_eq!(updated["data"]["pairs"][0]["manual_sites_increase"], 0);
    assert_eq!(
        updated["data"]["findings"].as_array().map(Vec::len),
        Some(1)
    );
    fs::write(root.path().join("src/lib.rs"), "fn changed() {}")?;
    run(root.path(), &["sarif"], false)?;
    Ok(())
}

#[test]
fn unknowns_missing_inputs_and_bad_selections_never_look_balanced() -> Result<()> {
    let root = fixture("fn example(s: &mut Scopes) { s.enter(); opaque(s); s.leave(); }")?;
    let row = measure(root.path())?;
    assert_eq!(row["data"]["status"], "partial");
    assert_eq!(row["measurement_confidence"]["complete"], false);
    assert_eq!(row["data"]["pairs"][0]["functions"][0]["status"], "unknown");
    assert_eq!(row["data"]["summary"]["potential_imbalance_locations"], 0);
    run(root.path(), &["sarif"], true)?;
    let sarif = read(root.path(), "rqlens.sarif")?;
    assert_eq!(
        sarif["runs"][0]["results"][0]["ruleId"],
        "rust.balance.unknown"
    );
    for source in ["fn unrelated() {}", "fn broken("] {
        fs::write(root.path().join("src/lib.rs"), source)?;
        let row = measure(root.path())?;
        assert_eq!(row["data"]["status"], "partial");
        assert!(row["data"]["summary"]["manual_sites"].is_null());
        assert!(row["data"]["pairs"][0]["manual_sites_increase"].is_null());
    }
    fs::remove_file(root.path().join("src/lib.rs"))?;
    assert_eq!(
        measure(root.path())?["data"]["pairs"][0]["status"],
        "unknown"
    );
    fs::write(root.path().join("rqlens.toml"), config("get_scopes()", 1))?;
    run(root.path(), &["measure", "balance-risk"], false)?;
    Ok(())
}

#[test]
fn opt_in_disabled_and_artifact_schema_are_explicit() -> Result<()> {
    let root = fixture("fn unrelated() {}")?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n",
    )?;
    let row = measure(root.path())?;
    assert_eq!(row["data"]["status"], "disabled");
    assert_eq!(row["data"]["summary"]["pair_count"], 0);
    assert!(row["data"]["summary"]["manual_sites"].is_null());
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["artifact-schema", "balance-risk"])
        .output()?;
    assert!(output.status.success());
    let schema: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        schema["properties"]["data"]["properties"]["model_version"]["const"],
        1
    );
    Ok(())
}
