use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

use crate::facts::{FileFacts, RunContext};
use crate::util::{project_relative_path, round2};

mod policy;
pub(crate) use policy::coverage as policy_coverage;

pub(super) fn produce(root: &Path, context: &RunContext) -> Result<Value> {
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
        .map(|fact| record(root, context, fact, &hidden))
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        right["missing_documentation_count"]
            .as_u64()
            .cmp(&left["missing_documentation_count"].as_u64())
            .then_with(|| left["module_id"].as_str().cmp(&right["module_id"].as_str()))
    });
    Ok(Value::Array(rows))
}

fn record(root: &Path, context: &RunContext, fact: &FileFacts, hidden: &BTreeSet<String>) -> Value {
    let counts = Counts::of(fact);
    let evaluation = policy::evaluation(root, fact, hidden);
    // Totals stay null when any part of the file's documentation is unknown.
    let known = |value: Value| if counts.unknown { Value::Null } else { value };
    let crate_docs_known = fact.identity_backend == "cargo_metadata"
        && fact.is_crate_root
        && !fact.graph.crate_documentation_unknown;
    json!({
        "findings": policy::findings(&evaluation),
        "documentation_evaluation": evaluation,
        "is_crate_root": evaluation["is_crate_root"],
        "module_key": fact.module_key,
        "module_id": fact.module_id,
        "package_name": fact.package_name,
        "target_name": fact.target_name,
        "path": project_relative_path(root, &fact.path),
        "public_item_count": known(json!(counts.total)),
        "visibility_scope": "syntactic_pub_excluding_doc_hidden",
        "documentation_model_version": 2,
        "documented_public_item_count": known(json!(counts.documented)),
        "missing_documentation_count": known(json!(counts.missing())),
        "documentation_percent": known(json!(round2(counts.percent()))),
        "observed_public_item_count": fact.graph.documentation_public_api_count,
        "observed_documented_public_item_count": fact.graph.documentation_documented_public_api_count,
        "documentation_limitations": fact.graph.documentation_limitations,
        "crate_level_documentation": crate_docs_known.then_some(fact.graph.has_crate_docs),
        "signals": counts.signals(fact),
        "source": "https://rust-lang.github.io/api-guidelines/documentation.html",
        "measurement_confidence": context.file_documentation_confidence(fact),
    })
}

/// One file's documented and undocumented public items.
struct Counts {
    total: usize,
    documented: usize,
    /// Whether scope or limitations leave the totals unknown.
    unknown: bool,
}

impl Counts {
    fn of(fact: &FileFacts) -> Self {
        let graph = &fact.graph;
        let total = graph.documentation_public_api_count.unwrap_or(0);
        Self {
            total,
            documented: graph
                .documentation_documented_public_api_count
                .unwrap_or(0)
                .min(total),
            unknown: graph.documentation_scope_unknown
                || !graph.documentation_limitations.is_empty()
                || graph.documentation_public_api_count.is_none()
                || graph.documentation_documented_public_api_count.is_none(),
        }
    }

    fn missing(&self) -> usize {
        self.total.saturating_sub(self.documented)
    }

    fn percent(&self) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            self.documented as f64 / self.total as f64 * 100.0
        }
    }

    fn signals(&self, fact: &FileFacts) -> Vec<String> {
        let missing = self.missing();
        let graph = &fact.graph;
        [
            (!self.unknown && missing > 0).then(|| format!("{missing} syntactically public items without documentation")),
            self.unknown.then(|| "documentation totals are unknown; observed literal counts are not complete API coverage".to_string()),
            (fact.is_crate_root && !graph.has_crate_docs && !graph.crate_documentation_unknown)
                .then(|| "crate-level documentation is missing".to_string()),
        ].into_iter().flatten().collect()
    }
}

// Out-of-line modules inherit explicit hidden ancestry, even when configured as
// separate source files. This is a syntax/file join, not external reachability.
fn hidden_files(facts: &[FileFacts]) -> BTreeSet<String> {
    let roots = facts
        .iter()
        .filter(|fact| fact.graph.documentation_hidden)
        .map(|fact| fact.path.clone())
        .collect::<BTreeSet<_>>();
    crate::util::closure(roots, |hidden| {
        facts
            .iter()
            .flat_map(|fact| {
                fact.graph
                    .module_files
                    .iter()
                    .filter(|child| child.documentation_hidden || hidden.contains(&fact.path))
                    .map(|child| child.path.clone())
            })
            .collect()
    })
}
