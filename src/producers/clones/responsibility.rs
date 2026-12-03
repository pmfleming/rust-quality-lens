//! Module-responsibility clones: files whose public surface, functions, type
//! and impl shapes and dependencies match.
use super::{Groups, MIN_RESPONSIBILITY_LINES, group, instance};
use crate::facts::FileFacts;
use crate::schema::{CloneGroup, CloneInstance as InstanceRow};
use crate::util::{normalize_slashes, round2, stable_hash};
use std::collections::{BTreeMap, HashSet};

pub(super) fn module_responsibility_rows(groups: &mut Groups, facts: &[FileFacts]) {
    let mut by_signature: BTreeMap<String, Vec<&FileFacts>> = BTreeMap::new();
    for fact in facts.iter().filter(|fact| responsibility_candidate(fact)) {
        by_signature
            .entry(module_responsibility_signature(fact))
            .or_default()
            .push(fact);
    }
    for (signature, facts) in by_signature {
        module_responsibility_row(groups, signature, facts);
    }
}

pub(super) fn responsibility_candidate(fact: &FileFacts) -> bool {
    fact.parse_status == "ok"
        && fact.source.source_nonblank_line_count >= MIN_RESPONSIBILITY_LINES
        && (fact.graph.public_api_count >= 2
            || fact.source.function_count >= 3
            || fact.items.types.len() + fact.items.impls.len() >= 2)
}

pub(super) fn module_responsibility_signature(fact: &FileFacts) -> String {
    format!(
        "target:{}|entrypoint:{}|api:{}|functions:{}|types:{}|impls:{}|deps:{}",
        fact.target_kind,
        fact.entrypoint_kind.as_deref().unwrap_or("none"),
        fact.graph.public_api_count,
        fact.source.function_count,
        type_shape_signature(fact),
        impl_shape_signature(fact),
        dependency_signature(fact),
    )
}

pub(super) fn type_shape_signature(fact: &FileFacts) -> String {
    let mut shapes = fact
        .items
        .types
        .iter()
        .map(|ty| {
            format!(
                "{}:{}:fields{}:variants{}:payload{}",
                ty.kind,
                ty.shape,
                bucket_count(ty.field_count),
                bucket_count(ty.variant_count),
                bucket_count(ty.variant_field_count)
            )
        })
        .collect::<Vec<_>>();
    shapes.sort();
    shapes.join(",")
}

pub(super) fn impl_shape_signature(fact: &FileFacts) -> String {
    let mut shapes = fact
        .items
        .impls
        .iter()
        .map(|imp| format!("methods{}", bucket_count(imp.method_count)))
        .collect::<Vec<_>>();
    shapes.sort();
    shapes.join(",")
}

pub(super) fn dependency_signature(fact: &FileFacts) -> String {
    let mut deps = fact
        .graph
        .dependencies
        .iter()
        .map(|dep| {
            dep.split("::")
                .last()
                .unwrap_or(dep.as_str())
                .to_ascii_lowercase()
        })
        .collect::<Vec<_>>();
    deps.sort();
    deps.dedup();
    deps.join(",")
}

pub(super) fn bucket_count(value: usize) -> &'static str {
    match value {
        0 => "0",
        1 => "1",
        2..=3 => "2-3",
        4..=7 => "4-7",
        _ => "8+",
    }
}

pub(super) fn module_responsibility_row(
    groups: &mut Groups,
    signature: String,
    facts: Vec<&FileFacts>,
) {
    if facts.len() < 2 {
        return;
    }
    let file_count = facts
        .iter()
        .map(|fact| normalize_slashes(&fact.path))
        .collect::<HashSet<_>>()
        .len();
    let largest =
        |count: fn(&FileFacts) -> usize| facts.iter().map(|fact| count(fact)).max().unwrap_or(0);
    let max_public_api_count = largest(|fact| fact.graph.public_api_count);
    let max_function_count = largest(|fact| fact.source.function_count);
    let score = round2(
        facts.len() as f64 * (8.0 + max_public_api_count as f64 + max_function_count as f64 * 1.5),
    );
    let signals = if file_count >= 2 {
        format!("similar module responsibility x{file_count}")
    } else {
        "same-file module responsibility repeat".to_string()
    };
    let mut row = group(
        "module-responsibility",
        stable_hash(&signature),
        score,
        facts.len(),
        file_count,
        signals,
    );
    row.signature = Some(signature);
    row.target_kind = Some(facts[0].target_kind.clone());
    row.entrypoint_kind = facts[0].entrypoint_kind.clone();
    row.is_entrypoint = Some(facts.iter().any(|fact| fact.is_entrypoint));
    row.max_public_api_count = Some(max_public_api_count);
    row.max_function_count = Some(max_function_count);
    groups.component(&row, "responsibility_instances", facts.len() as f64, score);
    groups.instances.extend(
        facts
            .into_iter()
            .map(|fact| responsibility_member(&row, fact)),
    );
    groups.groups.push(row);
}

pub(super) fn responsibility_member(row: &CloneGroup, fact: &FileFacts) -> InstanceRow {
    InstanceRow {
        module_key: Some(fact.module_key.clone()),
        target_kind: Some(fact.target_kind.clone()),
        entrypoint_kind: fact.entrypoint_kind.clone(),
        is_entrypoint: Some(fact.is_entrypoint),
        public_api_count: Some(fact.graph.public_api_count),
        function_count: Some(fact.source.function_count),
        sloc: Some(fact.source.source_nonblank_line_count),
        type_shapes: Some(type_shape_signature(fact)),
        impl_shapes: Some(impl_shape_signature(fact)),
        dependencies: Some(dependency_signature(fact)),
        ..instance(row, normalize_slashes(&fact.path))
    }
}
