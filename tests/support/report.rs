//! The policy report `check` and `enforce` print on stdout, and the SARIF
//! `sarif` exports beside the evidence.
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

/// The JSON report in `output`'s stdout, after any lines of text before it.
pub fn policy(output: &std::process::Output) -> Result<Value> {
    let text = String::from_utf8_lossy(&output.stdout);
    let start = match text.find('{') {
        Some(0) => 0,
        _ => text.find("\n{").context("no policy report on stdout")? + 1,
    };
    Ok(serde_json::from_str(&text[start..])?)
}

/// The report's evaluation of `rule`.
pub fn evaluation<'a>(policy: &'a Value, rule: &str) -> Result<&'a Value> {
    policy["policy_rule_evaluations"]
        .as_array()
        .context("rule evaluations")?
        .iter()
        .find(|row| row["rule_id"] == rule)
        .with_context(|| format!("no evaluation of {rule}: {policy}"))
}

/// The SARIF results for `rule` in `analysis/rqlens.sarif`.
pub fn sarif(analysis: &Path, rule: &str) -> Result<Vec<Value>> {
    let sarif: Value = serde_json::from_slice(&std::fs::read(analysis.join("rqlens.sarif"))?)?;
    let results = sarif["runs"][0]["results"].as_array().context("results")?;
    let matching = results.iter().filter(|row| row["ruleId"] == rule);
    Ok(matching.cloned().collect())
}

/// The SARIF in `analysis` carries the report's `findings` (the rows of
/// that key) for `rule` one for one, each as its `rqlens_finding`.
pub fn assert_sarif_carries(
    analysis: &Path,
    policy: &Value,
    findings: &str,
    rule: &str,
) -> Result<()> {
    let results = sarif(analysis, rule)?;
    let rows = policy[findings].as_array().context("report findings")?;
    let expected = rows.iter().filter(|row| row["rule_id"] == rule);
    let expected = expected.collect::<Vec<_>>();
    assert_eq!(results.len(), expected.len(), "{rule}: {results:?}");
    for finding in expected {
        assert!(
            results
                .iter()
                .any(|row| row["properties"]["rqlens_finding"] == *finding),
            "{rule}: {finding}"
        );
    }
    Ok(())
}
