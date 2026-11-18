//! Module cohesion: declaration diversity, change entropy, structural
//! relationship cohesion and bounded Git maintenance evidence.
use anyhow::Result;
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{Produced, Rows};
use crate::schema::{CohesionSummary, ModuleCohesion};
use crate::util::{project_relative_path, round2};

mod maintenance;
mod structural;

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Result<Produced> {
    let graph = context.module_graph();
    let changes = maintenance::churn(config, graph);
    let total_changes = changes
        .as_ref()
        .ok()
        .map(|changes| changes.values().sum::<u64>());
    let records = context
        .source_facts
        .iter()
        .filter(|fact| fact.source_metrics_available)
        .map(|fact| {
            let path = project_relative_path(&config.project_root, &fact.path);
            let changed_lines = changes
                .as_ref()
                .ok()
                .map(|changes| changes.get(&path).copied().unwrap_or_default());
            let change_share = changed_lines
                .zip(total_changes.filter(|total| *total > 0))
                .map(|(lines, total)| lines as f64 / total as f64);
            let (outbound, inbound) = graph.dependency_counts(&fact.module_id);
            let dimensions = [
                fact.source.function_count > 0,
                !fact.items.types.is_empty(),
                !fact.items.impls.is_empty(),
                fact.graph.public_api_count > 0,
            ]
            .into_iter()
            .filter(|present| *present)
            .count();
            ModuleCohesion {
                module_key: fact.module_key.clone(),
                module_id: fact.module_id.clone(),
                path,
                declaration_category_count: dimensions,
                responsibility_focus: round2(
                    (1.0 - dimensions.saturating_sub(1) as f64 / 3.0).max(0.0) * 100.0,
                ),
                outbound_dependencies: outbound,
                inbound_dependencies: inbound,
                changed_lines,
                change_share_percent: change_share.map(|share| round2(share * 100.0)),
                change_entropy_contribution: change_share
                    .map(|share| round2(entropy_contribution(share))),
            }
        })
        .collect::<Vec<_>>();
    let git_available = changes.is_ok();
    let maintenance = maintenance::produce(config, graph);
    let structural = structural::produce(config, context);
    let mut confidence: crate::contracts::MeasurementConfidence =
        serde_json::from_value(cohesion_confidence(context, git_available)?)?;
    for (part, evidence) in [
        ("maintenance history", &maintenance.confidence),
        ("structural cohesion", &structural.confidence),
    ] {
        if evidence["complete"] != true {
            confidence.mark_partial(&format!("{part} is incomplete"));
            for reason in ["missing_input", "unsupported_pattern"]
                .into_iter()
                .flat_map(|key| evidence[key].as_array().cloned().unwrap_or_default())
            {
                confidence.mark_partial(reason.as_str().unwrap_or_default());
            }
        }
    }
    let entropy = changes
        .as_ref()
        .ok()
        .zip(total_changes.filter(|total| *total > 0))
        .map(|(changes, total)| {
            round2(
                changes
                    .values()
                    .map(|lines| entropy_contribution(*lines as f64 / total as f64))
                    .sum(),
            )
        });
    let summary = CohesionSummary {
        module_count: records.len(),
        total_changed_lines: total_changes,
        change_entropy: entropy,
        entropy_model_version: 2,
        history_error: changes.as_ref().err().map(ToString::to_string),
    };
    let mut rows = Rows::default();
    rows.add(records)
        .add(vec![summary])
        .add(structural.types)
        .add(structural.methods)
        .add(maintenance.windows)
        .add(maintenance.ownership)
        .add(maintenance.authors)
        .add(maintenance.pairs)
        .add(maintenance.previous_owners);
    Ok(Produced::rows_with_confidence(
        rows,
        serde_json::to_value(confidence)?,
    ))
}

fn cohesion_confidence(context: &RunContext, git_available: bool) -> Result<Value> {
    let mut source = context.source_confidence();
    source["confidence_scope"] = json!("module_cohesion_and_change_entropy");
    source["observed_inputs"]["module_count"] = json!(context.source_facts.len());
    source["observed_inputs"]["git_history"] = json!(git_available);
    let mut confidence: crate::contracts::MeasurementConfidence = serde_json::from_value(source)?;
    if !git_available {
        confidence.mark_partial("git history unavailable or malformed");
    }
    context
        .identity_resolution
        .apply_confidence(&mut confidence);
    Ok(serde_json::to_value(confidence)?)
}

fn entropy_contribution(share: f64) -> f64 {
    if share <= 0.0 {
        0.0
    } else {
        -share * share.log2()
    }
}
