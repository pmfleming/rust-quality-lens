use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::config::LensConfig;
use crate::contracts::InputStatus;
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
    let coverage_documents = ["api_health.json", "rust_practices.json"]
        .into_iter()
        .filter_map(|file| Some((file.to_string(), read_optional(config, file)?)))
        .collect();
    let design_review = crate::design_review::evaluate(config);
    let design = design_review
        .findings
        .iter()
        .map(Finding::from_value)
        .collect::<Vec<_>>();
    add_findings(config, &design, &mut rules, &mut results);
    let external = crate::external::current_findings(config);
    let imported = external
        .findings
        .iter()
        .map(Finding::from_value)
        .collect::<Vec<_>>();
    add_findings(config, &imported, &mut rules, &mut results);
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
            "properties": {"design_review": design_review.evidence, "api_rule_coverage": crate::findings::api::coverage_view(config, &coverage_documents), "external_evidence_reasons": external.reasons, "external_evidence": external.documents, "practice_checks": evidence.checks()?, "artifact_status": artifact_status},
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
    for finding in findings {
        if finding.rule_id.is_empty() {
            continue;
        }
        rules.entry(finding.rule_id.clone()).or_insert_with(|| {
            let mut rule = json!({
                "id": finding.rule_id,
                "name": finding.rule_id.replace(['.', '-'], "_"),
                "shortDescription": {"text": finding.message},
            });
            if let Some(source) = &finding.help_uri {
                rule["helpUri"] = json!(source);
            }
            rule
        });
        let mut result = json!({"ruleId": finding.rule_id, "level": finding.level(), "message": {"text": finding.message}});
        if let Some(path) = &finding.path {
            result["locations"] = json!([{"physicalLocation": physical_location(path, finding)}]);
        }
        result["properties"]["rqlens_finding"] = finding.report(config);
        result["partialFingerprints"] =
            json!({format!("rqlens/{}", finding.identity_version): finding.id});
        if let Some(waiver) = finding.active_waiver(config) {
            result["suppressions"] =
                json!([{"kind": "external", "status": "accepted", "justification": waiver.reason}]);
        }
        if let Some(locations) = finding.detail_value().get("related_locations") {
            result["properties"]["related_locations"] = locations.clone();
        }
        results.push(result);
    }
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

fn read_optional(config: &LensConfig, file: &str) -> Option<Value> {
    let path = config.output_dir.join(file);
    let contents = fs::read_to_string(&path)
        .with_context(|| format!("reading {}", path.display()))
        .ok()?;
    let document: Value = serde_json::from_str(&contents).ok()?;
    crate::contracts::validated_current(document, file, &config.input_fingerprint())
        .ok()
        .filter(|artifact| artifact.current)
        .map(|artifact| artifact.document)
}
