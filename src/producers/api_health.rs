use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;

use crate::config::LensConfig;
use crate::facts::{FileFacts, RunContext};
use crate::util::{project_relative_path, round2};

mod policy;
pub(crate) use policy::coverage as policy_coverage;

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Result<Value> {
    let hidden = hidden_files(&context.source_facts);
    let mut rows = context
        .source_facts
        .iter()
        .filter(|fact| fact.parse_status == "ok" && !hidden.contains(&fact.path))
        .filter(|fact| {
            fact.graph.documentation_public_api_count != Some(0)
                || !fact.graph.documentation_limitations.is_empty()
                || fact.is_crate_root
        })
        .map(|fact| record(config, context, fact, &hidden))
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        right["missing_documentation_count"]
            .as_u64()
            .cmp(&left["missing_documentation_count"].as_u64())
            .then_with(|| left["module_id"].as_str().cmp(&right["module_id"].as_str()))
    });
    Ok(Value::Array(rows))
}

fn record(
    config: &LensConfig,
    context: &RunContext,
    fact: &FileFacts,
    hidden: &BTreeSet<String>,
) -> Value {
    let confidence = context.file_documentation_confidence(fact, false);
    let total = fact.graph.documentation_public_api_count.unwrap_or(0);
    let documented = fact
        .graph
        .documentation_documented_public_api_count
        .unwrap_or(0)
        .min(total);
    let missing = total.saturating_sub(documented);
    let unknown = fact.graph.documentation_scope_unknown
        || !fact.graph.documentation_limitations.is_empty()
        || fact.graph.documentation_public_api_count.is_none()
        || fact
            .graph
            .documentation_documented_public_api_count
            .is_none();
    let percent = if total == 0 {
        100.0
    } else {
        documented as f64 / total as f64 * 100.0
    };
    let crate_root = fact.is_crate_root;
    let evaluation = policy::evaluation(config, fact, hidden);
    let signals = [
                (!unknown && missing > 0).then(|| format!("{missing} syntactically public items without documentation")),
                unknown.then(|| "documentation totals are unknown; observed literal counts are not complete API coverage".to_string()),
                (crate_root && !fact.graph.has_crate_docs && !fact.graph.crate_documentation_unknown)
                    .then(|| "crate-level documentation is missing".to_string()),
            ].into_iter().flatten().collect::<Vec<_>>();
    json!({
        "findings": policy::findings(&evaluation),
        "documentation_evaluation": evaluation,
        "is_crate_root": evaluation["is_crate_root"],
        "module_key": fact.module_key,
        "module_id": fact.module_id,
        "package_name": fact.package_name,
        "target_name": fact.target_name,
        "path": project_relative_path(&config.project_root, &fact.path),
        "public_item_count": if unknown { Value::Null } else { json!(total) },
        "visibility_scope": "syntactic_pub_excluding_doc_hidden",
        "documentation_model_version": 2,
        "documented_public_item_count": if unknown { Value::Null } else { json!(documented) },
        "missing_documentation_count": if unknown { Value::Null } else { json!(missing) },
        "documentation_percent": if unknown { Value::Null } else { json!(round2(percent)) },
        "observed_public_item_count": fact.graph.documentation_public_api_count,
        "observed_documented_public_item_count": fact.graph.documentation_documented_public_api_count,
        "documentation_limitations": fact.graph.documentation_limitations,
        "crate_level_documentation": if fact.identity_backend == "cargo_metadata" && crate_root && !fact.graph.crate_documentation_unknown { Value::Bool(fact.graph.has_crate_docs) } else { Value::Null },
        "signals": signals,
        "source": "https://rust-lang.github.io/api-guidelines/documentation.html",
        "measurement_confidence": confidence,
    })
}

// Out-of-line modules inherit explicit hidden ancestry, even when configured as
// separate source files. This is a syntax/file join, not external reachability.
fn hidden_files(facts: &[FileFacts]) -> BTreeSet<String> {
    let mut hidden = facts
        .iter()
        .filter(|fact| fact.graph.documentation_hidden)
        .map(|fact| fact.path.clone())
        .collect::<BTreeSet<_>>();
    loop {
        let discovered = facts
            .iter()
            .flat_map(|fact| {
                fact.graph
                    .module_files
                    .iter()
                    .filter(|child| child.documentation_hidden || hidden.contains(&fact.path))
                    .map(|child| child.path.clone())
            })
            .collect::<BTreeSet<_>>();
        let additions = discovered.difference(&hidden).cloned().collect::<Vec<_>>();
        if additions.is_empty() {
            return hidden;
        }
        hidden.extend(additions);
    }
}
