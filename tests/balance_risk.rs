//! Real CLI contracts for advisory balance signals, unknowns and artifact freshness.
use anyhow::{Context, Result};
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
use project::Project;
use serde_json::{Value, json};

fn config(receiver: &str, baseline: usize) -> String {
    format!(
        "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[[balance_risk.pairs]]\nid='scopes'\npath='src/lib.rs'\nreceiver='{receiver}'\nenter='enter'\nleave='leave'\nbaseline_manual_sites={baseline}\n"
    )
}
fn fixture(source: &str) -> Result<Project> {
    let root = Project::library("balance-probe", source)?;
    root.write("rqlens.toml", &config("s", 1))?;
    Ok(root)
}
fn run(root: &Project, args: &[&str], success: bool) -> Result<()> {
    let mut command = root.command(args);
    project::expect(command.env("CARGO_NET_OFFLINE", "true"), success)?;
    Ok(())
}
/// `sarif`, which succeeds; its run.
fn sarif_run(root: &Project) -> Result<Value> {
    run(root, &["sarif"], true)?;
    let sarif: Value = serde_json::from_slice(&std::fs::read(root.join("analysis/rqlens.sarif"))?)?;
    Ok(sarif["runs"][0].clone())
}
/// `sarif`, which succeeds; its results.
fn sarif(root: &Project) -> Result<Vec<Value>> {
    Ok(sarif_run(root)?["results"]
        .as_array()
        .context("results")?
        .clone())
}
fn measure(root: &Project) -> Result<Value> {
    run(root, &["measure", "balance-risk"], true)?;
    let config = root.config_path();
    let select = |table: &str| evidence::tool_rows(&config, table, "balance-risk");
    let artifact = evidence::document(&config, "balance-risk", "balance_summary")?;
    let summary = artifact["records"][0].clone();
    let functions = select("balance_function")?;
    let pairs = select("balance_pair")?
        .into_iter()
        .map(|mut pair| {
            let own = functions
                .iter()
                .filter(|function| function["pair_id"] == pair["pair_id"]);
            pair["functions"] = Value::Array(own.cloned().collect());
            pair
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "data": {
            "status": summary["status"],
            "summary": summary,
            "pairs": pairs,
            "findings": evidence::findings(&config, "balance-risk")?,
        },
        "measurement_confidence": artifact["measurement_confidence"],
    }))
}

#[test]
fn cli_reports_real_locations_growth_sarif_and_rejects_stale_evidence() -> Result<()> {
    let source = "struct Scopes; impl Scopes { fn enter(&mut self) {} fn leave(&mut self) {} }\nfn first(s: &mut Scopes, flag: bool) {\n s.enter();\n if flag { let _ = \"🦀\"; return; }\n s.leave();\n}\nfn second(s: &mut Scopes) { s.enter(); s.leave(); }\n";
    let root = fixture(source)?;
    let report = measure(&root)?;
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
    let results = sarif(&root)?;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|row| row["level"] == "warning"));
    assert!(results.iter().any(|row| row["ruleId"] == leak["rule_id"]
        && row["locations"][0]["physicalLocation"]["region"]["startLine"] == 4));
    // Columns count Unicode code points from 1, as the run declares: the
    // crab before `return` is one column, not two UTF-16 units or 4 bytes.
    let line = source.lines().nth(3).context("line 4")?;
    let column = line[..line.find("return").context("return")?]
        .chars()
        .count()
        + 1;
    assert_eq!(leak["column"], column);
    let run_document = sarif_run(&root)?;
    assert_eq!(run_document["columnKind"], "unicodeCodePoints");
    let region = |row: &Value| row["locations"][0]["physicalLocation"]["region"].clone();
    assert!(
        results
            .iter()
            .any(|row| region(row)["startColumn"] == column)
    );
    // Report publication succeeds for warnings; no automatic blocking contract.
    run(&root, &["check"], true)?;
    root.write("rqlens.toml", &config("s", 2))?;
    run(&root, &["sarif"], false)?;
    let updated = measure(&root)?;
    assert_eq!(updated["data"]["pairs"][0]["manual_sites_increase"], 0);
    assert_eq!(
        updated["data"]["findings"].as_array().map(Vec::len),
        Some(1)
    );
    root.write("src/lib.rs", "fn changed() {}")?;
    run(&root, &["sarif"], false)?;
    Ok(())
}

#[test]
fn unknowns_missing_inputs_and_bad_selections_never_look_balanced() -> Result<()> {
    let root = fixture("fn example(s: &mut Scopes) { s.enter(); opaque(s); s.leave(); }")?;
    let row = measure(&root)?;
    assert_eq!(row["data"]["status"], "partial");
    assert_eq!(row["measurement_confidence"]["complete"], false);
    assert_eq!(row["data"]["pairs"][0]["functions"][0]["status"], "unknown");
    assert_eq!(row["data"]["summary"]["potential_imbalance_locations"], 0);
    assert_eq!(sarif(&root)?[0]["ruleId"], "rust.balance.unknown");
    for source in ["fn unrelated() {}", "fn broken("] {
        root.write("src/lib.rs", source)?;
        let row = measure(&root)?;
        assert_eq!(row["data"]["status"], "partial");
        assert!(row["data"]["summary"]["manual_sites"].is_null());
        assert!(row["data"]["pairs"][0]["manual_sites_increase"].is_null());
    }
    std::fs::remove_file(root.join("src/lib.rs"))?;
    assert_eq!(measure(&root)?["data"]["pairs"][0]["status"], "unknown");
    root.write("rqlens.toml", &config("get_scopes()", 1))?;
    run(&root, &["measure", "balance-risk"], false)?;
    Ok(())
}
