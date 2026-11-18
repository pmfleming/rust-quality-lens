//! Producer confidence and the in-memory view of a document producer's
//! output, from which its typed rows are projected.
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::tool::MeasureTool;

mod evidence;
pub(crate) use evidence::{InputState, InputStatus, MeasurementConfidence};

/// Artifact completeness: the producer's own confidence or the tool's default
/// inputs, narrowed by identity resolution and input-fingerprint completeness.
pub(crate) fn tool_confidence(
    tool: &MeasureTool,
    context: &RunContext,
    explicit: Option<Value>,
) -> anyhow::Result<MeasurementConfidence> {
    let mut confidence: MeasurementConfidence =
        serde_json::from_value(explicit.unwrap_or_else(|| match tool {
            MeasureTool::TypeHealth => context.type_confidence(),
            MeasureTool::ApiHealth => context.documentation_confidence(false),
            MeasureTool::Reliability => context.documentation_confidence(true),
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
pub(crate) fn artifact_document(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    mut payload: Value,
) -> anyhow::Result<Value> {
    crate::findings::normalize(config, &mut payload);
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
            crate::producers::api_health::policy_coverage(config, context);
    }
    let key = if payload.is_array() {
        "records"
    } else {
        "data"
    };
    document[key] = payload;
    Ok(document)
}
