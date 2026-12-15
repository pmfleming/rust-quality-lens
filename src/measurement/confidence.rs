//! Measurement confidence: the JSON a producer reports about how complete its
//! evidence is, and its typed form. JSON remains the public wire format;
//! missing fields and invalid states must not become empty evidence.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::facts::FileFacts;

pub(crate) fn evidence_confidence(
    scope: &str,
    required: &[&str],
    missing: &[String],
    unsupported: &[String],
) -> Value {
    let complete = missing.is_empty() && unsupported.is_empty();
    json!({"complete": complete, "partial": !complete, "confidence_scope": scope,
        "required_inputs": required, "observed_inputs": {}, "missing_input": missing,
        "stale_input": [], "unsupported_pattern": unsupported})
}

pub(crate) fn source_scan_confidence_with_errors(
    files: &[std::path::PathBuf],
    read_errors: Vec<String>,
) -> Value {
    let missing = missing_source_files(files.is_empty());
    let complete = missing.is_empty() && read_errors.is_empty();
    json!({
        "complete": complete,
        "partial": !complete,
        "confidence_scope": "source_scan",
        "required_inputs": ["rust_source_files"],
        "observed_inputs": {
            "rust_source_files": files.len(),
        },
        "missing_input": missing,
        "stale_input": [],
        "unsupported_pattern": read_errors,
    })
}

pub(crate) fn source_confidence_from_inventory(
    files: &[std::path::PathBuf],
    facts: &[FileFacts],
) -> Value {
    let mut missing = missing_source_files(files.is_empty());
    if !files.is_empty() && facts.is_empty() {
        missing.push("Rust syntax fact extraction returned no files");
    }
    let mut unsupported = unsupported_patterns(facts);
    let identity_fallback_files = facts
        .iter()
        .filter(|fact| {
            !matches!(
                fact.identity_backend.as_str(),
                "cargo_metadata" | "cargo_manifest"
            )
        })
        .count();
    if identity_fallback_files > 0 {
        unsupported.push(format!(
            "{identity_fallback_files} files used path-based identity fallback"
        ));
    }
    let complete = missing.is_empty() && unsupported.is_empty();
    let cargo_metadata_identity_files = facts
        .iter()
        .filter(|fact| fact.identity_backend == "cargo_metadata")
        .count();
    let syntax_fact_files = facts
        .iter()
        .filter(|fact| fact.parse_status == "ok")
        .count();
    let partial_source_metric_files = facts
        .iter()
        .filter(|fact| fact.parse_status != "ok" && fact.source_metrics_available)
        .count();
    let unreadable_source_files = facts
        .iter()
        .filter(|fact| !fact.source_metrics_available)
        .count();
    let tree_sitter_fallback_files = facts
        .iter()
        .filter(|fact| fact.syntax_backend == "tree-sitter-rust")
        .count();
    let tree_sitter_error_nodes = facts
        .iter()
        .map(|fact| fact.syntax_error_count)
        .sum::<usize>();
    json!({
        "complete": complete,
        "partial": !complete,
        "confidence_scope": "syntax_facts",
        "inventory_scope": "authored_syntax_before_cfg_and_macro_expansion",
        "required_inputs": ["rust_source_files", "rust_syntax_facts"],
        "observed_inputs": {
            "rust_source_files": files.len(),
            "rust_syntax_fact_files": syntax_fact_files,
            "partial_source_metric_files": partial_source_metric_files,
            "unreadable_source_files": unreadable_source_files,
            "tree_sitter_fallback_files": tree_sitter_fallback_files,
            "tree_sitter_error_nodes": tree_sitter_error_nodes,
            "cargo_metadata_identity_files": cargo_metadata_identity_files,
            "cargo_manifest_identity_files": facts.iter().filter(|fact| fact.identity_backend == "cargo_manifest").count(),
            "identity_fallback_files": identity_fallback_files,
        },
        "missing_input": missing,
        "stale_input": [],
        "unsupported_pattern": unsupported,
    })
}

fn missing_source_files(empty: bool) -> Vec<&'static str> {
    if empty {
        vec!["no Rust source files matched the configured paths"]
    } else {
        Vec::new()
    }
}

fn unsupported_patterns(facts: &[FileFacts]) -> Vec<String> {
    facts
        .iter()
        .filter(|fact| fact.parse_status != "ok")
        .map(|fact| format!("{}: {}", fact.path, fact.parse_status))
        .chain(
            facts
                .iter()
                .flat_map(|fact| fact.graph.unsupported_patterns.clone()),
        )
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfidenceState {
    Complete,
    Partial,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "ConfidenceWire", into = "ConfidenceWire")]
pub(crate) struct MeasurementConfidence {
    state: ConfidenceState,
    details: Map<String, Value>,
}

#[derive(Deserialize, Serialize)]
struct ConfidenceWire {
    complete: bool,
    partial: bool,
    #[serde(flatten)]
    details: Map<String, Value>,
}

impl TryFrom<ConfidenceWire> for MeasurementConfidence {
    type Error = &'static str;

    fn try_from(wire: ConfidenceWire) -> std::result::Result<Self, Self::Error> {
        let state = match (wire.complete, wire.partial) {
            (true, false) => ConfidenceState::Complete,
            (false, true) => ConfidenceState::Partial,
            _ => return Err("inconsistent measurement confidence"),
        };
        Ok(Self {
            state,
            details: wire.details,
        })
    }
}

impl From<MeasurementConfidence> for ConfidenceWire {
    fn from(confidence: MeasurementConfidence) -> Self {
        Self {
            complete: confidence.is_complete(),
            partial: !confidence.is_complete(),
            details: confidence.details,
        }
    }
}

impl MeasurementConfidence {
    pub(crate) fn is_complete(&self) -> bool {
        self.state == ConfidenceState::Complete
    }

    pub(crate) fn mark_partial(&mut self, reason: &str) {
        self.state = ConfidenceState::Partial;
        let missing = self
            .details
            .entry("missing_input")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(missing) = missing.as_array_mut() {
            let reason = Value::String(reason.to_string());
            if !missing.contains(&reason) {
                missing.push(reason);
            }
        }
    }

    pub(crate) fn insert(&mut self, key: &str, value: Value) {
        self.details.insert(key.to_string(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::MeasurementConfidence;
    use anyhow::Result;
    use serde_json::json;

    #[test]
    fn confidence_cannot_represent_contradictory_or_missing_states() -> Result<()> {
        for value in [
            json!({}),
            json!({"complete": true, "partial": true}),
            json!({"complete": false, "partial": false}),
        ] {
            assert!(serde_json::from_value::<MeasurementConfidence>(value).is_err());
        }
        let mut confidence: MeasurementConfidence = serde_json::from_value(
            json!({"complete": true, "partial": false, "confidence_scope": "test"}),
        )?;
        confidence.mark_partial("input changed");
        let wire = serde_json::to_value(confidence)?;
        assert_eq!(wire["complete"], false);
        assert_eq!(wire["partial"], true);
        assert_eq!(wire["confidence_scope"], "test");
        assert_eq!(wire["missing_input"], json!(["input changed"]));
        Ok(())
    }
}
