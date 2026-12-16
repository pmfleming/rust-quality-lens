//! Configured module-boundary rules evaluated over the dependency graph.
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

use crate::config::ArchitectureConfig;
use crate::facts::{ModuleGraph, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::Finding;

mod rules;
use rules::ArchitectureViolation;

pub(super) fn produce(
    architecture: &ArchitectureConfig,
    root: &Path,
    context: &RunContext,
) -> Result<Produced> {
    let graph = context.module_graph();
    let evaluation = rules::evaluate(architecture, graph);
    let mut confidence = context.semantic_confidence(context.source_confidence())?;
    if !architecture.rules.is_empty() && evaluation.unresolved_references > 0 {
        mark_unresolved(&mut confidence, evaluation.unresolved_references);
    }
    let mut findings = evaluation
        .violations
        .into_iter()
        .map(|violation| violation_finding(graph, violation))
        .collect::<Vec<_>>();
    crate::findings::identify(root, &mut findings);
    let mut rows = Rows::default();
    rows.add(findings);
    Ok(Produced::rows_with_confidence(rows, confidence))
}

/// Marks `confidence` partial: rules cannot judge dependency references
/// that were not resolved.
fn mark_unresolved(confidence: &mut Value, unresolved: usize) {
    let Some(object) = confidence.as_object_mut() else {
        return;
    };
    object.insert("complete".to_string(), Value::Bool(false));
    object.insert("partial".to_string(), Value::Bool(true));
    if let Some(patterns) = object
        .entry("unsupported_pattern".to_string())
        .or_insert_with(|| json!([]))
        .as_array_mut()
    {
        patterns.push(json!(format!(
            "{unresolved} dependency references were unresolved"
        )));
    }
}

/// The finding for one boundary violation, located at its source module.
fn violation_finding(graph: &ModuleGraph, violation: ArchitectureViolation) -> Finding {
    let source = graph.modules.get(&violation.source_module_id);
    let detail = json!({
        "source_module_id": violation.source_module_id,
        "target_module_id": violation.target_module_id,
    });
    Finding {
        rule_id: violation.rule_id,
        message: violation.message,
        severity: violation.level.as_str().into(),
        category: Some("static-finding".into()),
        kind: Some("architecture-boundary".into()),
        path: source.map(|module| module.path.to_string_lossy().to_string()),
        package_name: source.map(|module| module.package_name.clone()),
        target_name: source.map(|module| module.target_name.clone()),
        module_key: source.map(|module| module.module_key.clone()),
        help_uri: Some("configured_architecture_rule".into()),
        policy_selected: true,
        detail: Some(detail.to_string()),
        ..Finding::default()
    }
}
