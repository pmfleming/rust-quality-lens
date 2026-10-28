//! Native authored documentation coverage, separate from diagnostic/structural totals.
use serde_json::{Value, json};
use std::collections::BTreeSet;

use crate::config::LensConfig;
use crate::facts::{FileFacts, RunContext};
use crate::findings::api::{DOCS_RULE, DOCS_UNIT};
use crate::util::project_relative_path;

pub(crate) fn coverage(config: &LensConfig, context: &RunContext) -> Value {
    let hidden = super::hidden_files(&context.source_facts);
    let files = context
        .source_facts
        .iter()
        .map(|fact| evaluation(config, fact, &hidden))
        .collect::<Vec<_>>();
    let source_paths = context
        .source_files
        .iter()
        .map(|path| project_relative_path(&config.project_root, path))
        .collect::<BTreeSet<_>>();
    let fact_paths = files
        .iter()
        .filter_map(|file| file["path"].as_str())
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    let inventory_complete =
        !source_paths.is_empty() && source_paths.len() == files.len() && source_paths == fact_paths;
    json!({"model_version": 1, "contract_digest": crate::findings::api::contract_digest(), "documentation_model_version": 2, "rule_id": DOCS_RULE, "counting_unit": DOCS_UNIT,
        "inventory_complete": inventory_complete, "source_files": source_paths,
        "source_file_count": context.source_files.len(), "files": files,
        "scope": "Configured authored syntax, not compiler-reachable API; excludes explicit hidden ancestry, syntactically test-only items and Cargo test/bench/example targets."})
}

pub(super) fn evaluation(
    config: &LensConfig,
    fact: &FileFacts,
    hidden: &BTreeSet<String>,
) -> Value {
    let excluded = !fact.graph.documentation_mount_ambiguous
        && (hidden.contains(&fact.path) || fact.graph.documentation_test_scope);
    let reason = if excluded { None } else { incomplete(fact) };
    let missing = fact
        .graph
        .documentation_production_public_api_count
        .zip(
            fact.graph
                .documentation_production_documented_public_api_count,
        )
        .map(|(total, documented)| total.saturating_sub(documented));
    let root_known = fact.identity_backend == "cargo_metadata";
    json!({"path": project_relative_path(&config.project_root, &fact.path), "package_name": fact.package_name,
        "target_name": fact.target_name, "cargo_roots": fact.graph.documentation_cargo_roots, "is_crate_root": if root_known { json!(fact.is_crate_root) } else { Value::Null }, "counting_unit": DOCS_UNIT,
        "status": if excluded { "out-of-scope" } else if reason.is_some() { "incomplete" } else { "complete" },
        "reason": reason, "ambiguous_mount": fact.graph.documentation_mount_ambiguous, "unknown_ancestry_or_scope": fact.graph.documentation_scope_unknown, "hidden_ancestry": hidden.contains(&fact.path), "test_scope": fact.graph.documentation_test_scope,
        "public_item_count": if excluded { json!(0) } else { json!(fact.graph.documentation_production_public_api_count) },
        "documented_public_item_count": if excluded { json!(0) } else { json!(fact.graph.documentation_production_documented_public_api_count) },
        "missing_public_item_count": if excluded { json!(0) } else { json!(missing) },
        "missing_crate_documentation": if excluded { json!(false) } else if !root_known || (fact.is_crate_root && fact.graph.crate_documentation_unknown) { Value::Null } else { json!(fact.is_crate_root && !fact.graph.has_crate_docs) },
        "limitations": fact.graph.documentation_production_limitations})
}

fn incomplete(fact: &FileFacts) -> Option<&'static str> {
    if fact.parse_status != "ok" {
        return Some("parsed authored documentation inventory unavailable");
    }
    if fact.identity_backend != "cargo_metadata" {
        return Some(
            "complete Cargo target attribution unavailable; partial manifest fallback cannot certify custom crate roots",
        );
    }
    if fact
        .graph
        .documentation_production_public_api_count
        .is_none()
        || fact
            .graph
            .documentation_production_documented_public_api_count
            .is_none()
    {
        return Some("helper lacks production documentation capability");
    }
    if fact
        .graph
        .documentation_production_public_api_count
        .zip(
            fact.graph
                .documentation_production_documented_public_api_count,
        )
        .is_some_and(|(total, documented)| documented > total)
    {
        return Some("production documentation counters are inconsistent");
    }
    if fact.graph.documentation_scope_unknown
        || !fact.graph.documentation_production_limitations.is_empty()
        || (fact.is_crate_root && fact.graph.crate_documentation_unknown)
    {
        return Some(
            "generated/conditional/nonliteral production documentation or ownership scope is unknown",
        );
    }
    None
}

pub(super) fn findings(evaluation: &Value) -> Vec<Value> {
    if evaluation["status"] != "complete" {
        return Vec::new();
    }
    if evaluation["missing_public_item_count"]
        .as_u64()
        .unwrap_or(0)
        == 0
        && evaluation["missing_crate_documentation"] != true
    {
        return Vec::new();
    }
    vec![
        json!({"rule_id": DOCS_RULE, "category": "static-finding", "severity": "warning", "scope": "production",
        "message": "source file has undocumented authored public API obligations", "counting_unit": DOCS_UNIT,
        "path": evaluation["path"], "package_name": evaluation["package_name"], "target_name": evaluation["target_name"],
        "missing_public_item_count": evaluation["missing_public_item_count"], "missing_crate_documentation": evaluation["missing_crate_documentation"],
        "source": "https://rust-lang.github.io/api-guidelines/documentation.html#c-crate-doc",
        "documentation_evaluation": evaluation}),
    ]
}
