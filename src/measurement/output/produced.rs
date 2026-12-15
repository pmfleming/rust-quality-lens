//! From a producer's output to its publication: the tool's final confidence
//! and, for a document producer, the in-memory view of its output from which
//! its typed rows are projected.
use serde_json::{Value, json};
use std::path::Path;

use super::{Produced, Publication};
use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::MeasurementConfidence;
use crate::tool::MeasureTool;

impl Publication {
    /// What `measure` publishes for a producer's output: typed rows with the
    /// tool's final confidence, or a document view to project rows from.
    pub(crate) fn from_produced(
        tool: &MeasureTool,
        config: &LensConfig,
        context: &RunContext,
        produced: Produced,
    ) -> anyhow::Result<Self> {
        Ok(match produced {
            Produced::Document(payload) => Self::new(
                tool.name(),
                artifact_document(tool, &config.project_root, context, payload)?,
            ),
            Produced::Rows(output) => Self::rows(
                tool.name(),
                serde_json::to_value(tool_confidence(tool, context, output.confidence)?)?,
                output.rows,
            ),
        })
    }
}

/// Artifact completeness: the producer's own confidence or the tool's default
/// inputs, narrowed by identity resolution and input-fingerprint completeness.
fn tool_confidence(
    tool: &MeasureTool,
    context: &RunContext,
    explicit: Option<Value>,
) -> anyhow::Result<MeasurementConfidence> {
    let mut confidence: MeasurementConfidence =
        serde_json::from_value(explicit.unwrap_or_else(|| match tool {
            MeasureTool::TypeHealth => context.type_confidence(),
            MeasureTool::ApiHealth => context.documentation_confidence(),
            MeasureTool::Reliability => context.safety_confidence(),
            _ => context.source_confidence(),
        }))?;
    if tool.requires_semantic_identity() {
        context
            .identity_resolution
            .apply_confidence(&mut confidence);
    }
    if context.snapshot.fingerprint["complete"] != true {
        confidence.mark_partial("quality input fingerprint is incomplete");
    }
    Ok(confidence)
}

/// `{tool, input_fingerprint, measurement_confidence, data | records}` with
/// identified findings: what `findings::rows::projected_rows` reads.
fn artifact_document(
    tool: &MeasureTool,
    root: &Path,
    context: &RunContext,
    mut payload: Value,
) -> anyhow::Result<Value> {
    crate::findings::normalize(root, &mut payload);
    let confidence = tool_confidence(
        tool,
        context,
        payload.get("measurement_confidence").cloned(),
    )?;
    let mut document = json!({
        "tool": tool.name(),
        "input_fingerprint": context.snapshot.fingerprint,
        "measurement_confidence": confidence,
    });
    if matches!(tool, MeasureTool::ApiHealth) {
        document["api_policy_coverage"] =
            crate::producers::api_health::policy_coverage(root, context);
    }
    let key = if payload.is_array() {
        "records"
    } else {
        "data"
    };
    document[key] = payload;
    Ok(document)
}
