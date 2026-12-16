use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::LensConfig;
use crate::evidence::InputStatus;
use crate::evidence::{Evidence, FINDING_TOOLS};
use crate::schema::Finding;
use crate::util::write_json;

#[cfg(test)]
#[path = "sarif_reporting_tests.rs"]
mod reporting_tests;

pub(crate) fn write(config: &LensConfig, output: Option<PathBuf>) -> Result<PathBuf> {
    let evidence = Evidence::load(config)?;
    let mut rules = BTreeMap::<String, Value>::new();
    let mut results = Vec::new();
    let mut artifact_status = BTreeMap::new();
    for tool in FINDING_TOOLS {
        let state = evidence.state(tool);
        if state.status == InputStatus::Stale {
            bail!("SARIF input {tool} is stale; rerun measurement");
        }
        if state.status != InputStatus::Missing {
            add_findings(config, &evidence.findings(tool)?, &mut rules, &mut results);
        }
        artifact_status.insert(tool, state);
    }
    let design_review = crate::design_review::evaluate(config);
    let design = design_review
        .findings
        .iter()
        .map(Finding::from_value)
        .collect::<Vec<_>>();
    add_findings(config, &design, &mut rules, &mut results);
    let external = crate::external::current_findings(config, &evidence);
    add_findings(config, &external.findings, &mut rules, &mut results);
    let document = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "rust-quality-lens",
                    "informationUri": "https://github.com/pmfleming/rust-quality-lens",
                    "rules": rules.into_values().collect::<Vec<_>>(),
                }
            },
            "results": results,
            // SARIF 2.1.0 §3.14.27 requires the unit of `startColumn`. Every
            // finding column counts Unicode code points from 1: rustc's and
            // Clippy's `column_start`, and syntax spans' characters plus one.
            "columnKind": "unicodeCodePoints",
            "properties": {"design_review": design_review.evidence, "api_rule_coverage": evidence.api_rule_coverage(), "external_evidence_reasons": external.reasons, "external_evidence": external.documents, "practice_checks": evidence.checks()?, "artifact_status": artifact_status},
        }]
    });
    let output = output.unwrap_or_else(|| config.output_dir.join("rqlens.sarif"));
    write_json(&output, &document)?;
    Ok(output)
}

fn add_findings(
    config: &LensConfig,
    findings: &[Finding],
    rules: &mut BTreeMap<String, Value>,
    results: &mut Vec<Value>,
) {
    for finding in findings
        .iter()
        .filter(|finding| !finding.rule_id.is_empty())
    {
        rules
            .entry(finding.rule_id.clone())
            .or_insert_with(|| rule(finding));
        results.push(result(config, finding));
    }
}

fn rule(finding: &Finding) -> Value {
    let mut rule = json!({
        "id": finding.rule_id,
        "name": finding.rule_id.replace(['.', '-'], "_"),
        "shortDescription": {"text": finding.message},
    });
    if let Some(source) = &finding.help_uri {
        rule["helpUri"] = json!(source);
    }
    rule
}

fn result(config: &LensConfig, finding: &Finding) -> Value {
    let mut result = json!({
        "ruleId": finding.rule_id,
        "level": finding.level(),
        "message": {"text": finding.message},
        "properties": {"rqlens_finding": finding.report(config)},
        "partialFingerprints": {format!("rqlens/{}", finding.identity_version): finding.id},
    });
    if let Some(path) = &finding.path {
        result["locations"] = json!([{"physicalLocation": physical_location(path, finding)}]);
    }
    if let Some(waiver) = finding.active_waiver(config) {
        result["suppressions"] =
            json!([{"kind": "external", "status": "accepted", "justification": waiver.reason}]);
    }
    if let Some(locations) = finding.detail_value().get("related_locations") {
        result["properties"]["related_locations"] = locations.clone();
    }
    result
}

fn physical_location(path: &str, finding: &Finding) -> Value {
    let mut location = json!({"artifactLocation": {"uri": path.replace('\\', "/")}});
    if let Some(line) = finding.line.filter(|line| *line > 0) {
        location["region"] = json!({"startLine": line});
        if let Some(column) = finding.column.filter(|column| *column > 0) {
            location["region"]["startColumn"] = json!(column);
        }
    }
    location
}
