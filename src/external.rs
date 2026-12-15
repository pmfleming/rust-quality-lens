use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, fs};

use crate::config::LensConfig;
use crate::contracts::InputStatus;
use crate::evidence::Evidence;
use crate::measurement::{InputSnapshot, Publication, Rows};
use crate::schema::{ExternalMetric, ExternalReport, Finding};

/// Evidence tool name of an imported adapter report.
fn tool(adapter: &str) -> String {
    format!("external:{adapter}")
}

/// Stores an imported report under the input fingerprint its producer
/// claimed, so it only counts while that fingerprint is current.
pub(crate) fn ingest(config: &LensConfig, adapter: &str, input: &Path) -> Result<PathBuf> {
    let document: Value = serde_json::from_str(
        &fs::read_to_string(input)
            .with_context(|| format!("reading external evidence {}", input.display()))?,
    )
    .with_context(|| format!("parsing external evidence {}", input.display()))?;
    validate(adapter, &document)?;
    let complete = document["status"] == "completed" && document["confidence"]["complete"] == true;
    let confidence = json!({
        "complete": complete,
        "partial": !complete,
        "confidence_scope": "imported_external_report",
        "required_inputs": ["producer input fingerprint"],
        "missing_input": if complete { Vec::<String>::new() } else { vec![format!("{adapter} report is not complete")] },
    });
    let mut findings = document["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|raw| external_finding(adapter, &document["tool"], raw))
        .collect::<Vec<_>>();
    crate::findings::normalize_records(&config.project_root, &mut findings);
    crate::findings::policy_context(&config.policy, &mut findings);
    let mut rows = Rows::default();
    rows.add(vec![ExternalReport {
        adapter: adapter.into(),
        producer_name: document["tool"]["name"].as_str().unwrap_or_default().into(),
        producer_version: document["tool"]["version"]
            .as_str()
            .unwrap_or_default()
            .into(),
        status: document["status"].as_str().unwrap_or_default().into(),
        source_file: crate::util::normalize_slashes(input),
        scope: document["scope"].to_string(),
    }])
    .add(findings.iter().map(Finding::from_value).collect::<Vec<_>>())
    .add(
        document["metrics"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|metric| ExternalMetric {
                adapter: adapter.into(),
                detail: metric.to_string(),
            })
            .collect::<Vec<_>>(),
    );
    let snapshot = InputSnapshot::recorded(
        document["input_fingerprint"].clone(),
        crate::toolchain::snapshot(&config.project_root),
    );
    let store = crate::store::Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        crate::measurement::publish_in(
            transaction,
            config,
            &snapshot,
            &Publication::rows(tool(adapter), confidence, rows),
        )
    })?;
    Ok(store.path().to_path_buf())
}

fn validate(adapter: &str, document: &Value) -> Result<()> {
    ensure!(
        !adapter.is_empty()
            && adapter
                .chars()
                .all(|character| character.is_ascii_alphanumeric()
                    || ['-', '_'].contains(&character)),
        "external adapter must contain only ASCII letters, digits, '-' or '_'"
    );
    for field in ["name", "version"] {
        ensure!(
            document["tool"][field]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()),
            "external evidence requires nonempty tool.{field}"
        );
    }
    ensure!(
        ["completed", "failed", "partial", "unavailable"]
            .contains(&document["status"].as_str().unwrap_or_default()),
        "external evidence status must be completed, failed, partial, or unavailable"
    );
    for field in ["findings", "metrics"] {
        ensure!(
            document[field].is_array(),
            "external evidence {field} must be an array"
        );
    }
    ensure!(
        ["scope", "confidence"]
            .iter()
            .all(|field| document[*field].is_object()),
        "external evidence requires scope and confidence objects"
    );
    validate_findings(&document["findings"])
}

/// Imported findings need a rule, a severity, a message and valid locations.
fn validate_findings(values: &Value) -> Result<()> {
    let values = values
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("external evidence findings must be an array"))?;
    for value in values {
        ensure!(
            value["rule_id"]
                .as_str()
                .is_some_and(|rule| !rule.trim().is_empty())
                && matches!(
                    value["severity"].as_str(),
                    Some("error" | "warning" | "advisory")
                )
                && value["message"].is_string(),
            "external finding requires a rule ID, a valid severity and a message"
        );
        if let Some(disposition) = value.get("disposition") {
            ensure!(
                matches!(
                    disposition.as_str(),
                    Some("block" | "warn" | "review" | "info")
                ),
                "invalid finding disposition"
            );
        }
        for field in ["line", "column"] {
            ensure!(
                value[field].is_null() || value[field].as_u64().is_some_and(|number| number > 0),
                "invalid finding {field}"
            );
        }
        ensure!(
            value["path"].is_null() || value["path"].is_string(),
            "invalid finding path"
        );
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct ExternalEvidence {
    pub(crate) findings: Vec<Finding>,
    pub(crate) reasons: Vec<String>,
    pub(crate) documents: BTreeMap<String, Value>,
}

/// Imported reports enter policy/export only when their producer linked the current inputs.
pub(crate) fn current_findings(config: &LensConfig, evidence: &Evidence) -> ExternalEvidence {
    let mut external = ExternalEvidence::default();
    let reports = evidence.tagged_rows::<ExternalReport>().unwrap_or_default();
    if reports.is_empty() {
        external
            .reasons
            .push("No imported external reports are available".into());
    }
    for adapter in config.policy.external_adapters() {
        if !reports.iter().any(|(_, report)| report.adapter == adapter) {
            external.reasons.push(format!(
                "Required external adapter {adapter} has no imported report"
            ));
        }
    }
    for (tool, report) in reports {
        let state = evidence.state(&tool);
        if state.status != InputStatus::Available {
            external.reasons.push(format!(
                "{}: external evidence is incomplete, stale or not source-linked ({:?})",
                report.adapter, state.status
            ));
            continue;
        }
        external
            .findings
            .extend(evidence.findings(&tool).unwrap_or_default());
        external.documents.insert(
            report.adapter.clone(),
            serde_json::to_value(&report).unwrap_or_default(),
        );
    }
    external
}

fn external_finding(adapter: &str, producer: &Value, raw: &Value) -> Value {
    let rule = raw["rule_id"].as_str().unwrap_or_default();
    let mut finding = raw.clone();
    finding["rule_id"] = json!(format!("external.{adapter}.{rule}"));
    finding["producer"] = producer.clone();
    finding
}

#[cfg(test)]
mod tests {
    use super::validate;
    use crate::evidence::Evidence;
    use serde_json::json;

    #[test]
    fn imported_findings_require_producer_source_identity() -> anyhow::Result<()> {
        assert!(validate("cargo-crap", &json!({})).is_err());
        assert!(
            validate(
                "cargo-crap",
                &json!({
                    "tool": {"name": "cargo-crap", "version": "1.0.0"},
                    "status": "completed", "scope": {}, "findings": [], "metrics": [],
                    "confidence": {"complete": true}
                })
            )
            .is_ok()
        );
        let (root, config) = crate::test_support::source_project(Some("pub fn a() {}"))?;
        let current = || -> anyhow::Result<super::ExternalEvidence> {
            Ok(super::current_findings(&config, &Evidence::load(&config)?))
        };
        let report = root.path().join("report.json");
        let mut evidence = json!({"tool":{"name":"other","version":"1"},"status":"completed","scope":{},
            "confidence":{"complete":true},"metrics":[],"findings":[{"rule_id":"rule","message":"problem","severity":"warning","path":"src/lib.rs","line":1}]});
        std::fs::write(&report, serde_json::to_vec(&evidence)?)?;
        super::ingest(&config, "other", &report)?;
        assert!(current()?.findings.is_empty());
        evidence["input_fingerprint"] = config.input_fingerprint("external evidence");
        std::fs::write(&report, serde_json::to_vec(&evidence)?)?;
        super::ingest(&config, "other", &report)?;
        let imported = current()?;
        assert!(imported.reasons.is_empty(), "{:?}", imported.reasons);
        assert_eq!(imported.findings[0].rule_id, "external.other.rule");
        std::fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
        assert!(current()?.findings.is_empty());
        Ok(())
    }
}
