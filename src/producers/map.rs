//! Architecture map: per-module risk scores over the dependency graph.
use anyhow::Result;
use std::collections::BTreeSet;

use crate::config::LensConfig;
use crate::facts::{ModuleGraph, ModuleInfo, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::{MapEdge, MapNode, ScoreComponent};
use crate::store::Transaction;
use crate::util::normalize_slashes;
use artifacts::{MapEvidence, module_metric};

mod artifacts;

pub(super) fn produce(
    config: &LensConfig,
    context: &RunContext,
    evidence: &Transaction<'_>,
) -> Result<Produced> {
    let graph = context.module_graph();
    let map = MapEvidence::load(config, graph, &context.snapshot.fingerprint, evidence);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut components = Vec::new();
    for module in graph.modules.values() {
        nodes.push(node(graph, module, &map, &mut components));
        edges.extend(module_edges(graph, module, &map));
    }
    let confidence = context.semantic_confidence(
        map.measurement_confidence(&context.source_files, &context.source_facts),
    )?;
    let mut rows = Rows::default();
    rows.add(nodes).add(edges).add(components).add(map.inputs());
    Ok(Produced::rows_with_confidence(rows, confidence))
}

fn node(
    graph: &ModuleGraph,
    module: &ModuleInfo,
    map: &MapEvidence,
    components: &mut Vec<ScoreComponent>,
) -> MapNode {
    let (outbound, inbound) = graph.dependency_counts(&module.key);
    let scores = map.risk_scores(graph, module);
    let path = normalize_slashes(&module.path);
    components.extend(score_components(
        &scores.score_components,
        &path,
        &module.key,
    ));
    let artifacts = &map.artifacts;
    let metric = |index: &Option<std::collections::BTreeMap<String, f64>>| {
        index
            .as_ref()
            .and_then(|index| module_metric(index, module))
    };
    let correctness = artifacts
        .correctness
        .as_ref()
        .map(|index| index.for_module_identity(&module.key, &module.module_key));
    let git = map.history_for(&module.key);
    let layer = module.layer();
    MapNode {
        id: module.key.clone(),
        module_id: module.key.clone(),
        label: module.module_key.clone(),
        module_key: module.module_key.clone(),
        package_name: module.package_name.clone(),
        target_name: module.target_name.clone(),
        identity_backend: module.identity_backend.clone(),
        path,
        target_kind: module.target_kind.clone(),
        entrypoint_kind: module.entrypoint_kind.clone(),
        is_entrypoint: module.is_entrypoint,
        layer: layer.into(),
        layer_color: layer_color(layer).into(),
        sloc: module.source_nonblank_line_count,
        public_api_count: module.public_api_count,
        outbound_dependencies: outbound,
        inbound_dependencies: inbound,
        layer_violation_count: map.violation_count(&module.key),
        cycle_member: map.in_cycle(&module.key),
        maintainability_risk: scores.maintainability_risk,
        change_risk: scores.change_risk,
        correctness_risk: scores.correctness_risk,
        quality_risk: scores.quality_risk,
        architectural_risk: scores.architectural_risk,
        total_score: scores.total_score,
        unknown_metrics: scores.unknown_metrics.join(","),
        complexity_score: metric(&artifacts.hotspots),
        test_count: correctness.as_ref().map(|facts| facts.test_count),
        failed_test_count: correctness.as_ref().map(|facts| facts.failed_count),
        unknown_test_count: correctness.as_ref().map(|facts| facts.unknown_count),
        skipped_test_count: correctness.as_ref().map(|facts| facts.skipped_count),
        line_coverage_percent: metric(&artifacts.coverage),
        locality_risk: metric(&artifacts.locality),
        leverage_pressure: metric(&artifacts.leverage),
        churn: git.churn,
        commit_count: git.commits,
        contributor_count: git.contributors,
        defect_commit_count: git.defects,
        cochange_count: git.cochanges,
    }
}

/// Rows for the components each of a module's scores sums, by score.
fn score_components<'a>(
    components: &'a serde_json::Value,
    path: &'a str,
    module: &'a str,
) -> impl Iterator<Item = ScoreComponent> + 'a {
    let scores = components.as_object().into_iter().flatten();
    scores.flat_map(move |(category, items)| {
        items
            .as_array()
            .into_iter()
            .flatten()
            .map(move |item| ScoreComponent {
                kind: format!("map:{category}"),
                path: path.into(),
                subject: module.into(),
                signal: item["signal"].as_str().unwrap_or_default().into(),
                raw: item["raw"]
                    .as_f64()
                    .or_else(|| item["raw"].as_bool().map(f64::from))
                    .unwrap_or_default(),
                contribution: item["contribution"].as_f64().unwrap_or_default(),
            })
    })
}

fn module_edges(graph: &ModuleGraph, module: &ModuleInfo, map: &MapEvidence) -> Vec<MapEdge> {
    let join = |items: Option<&BTreeSet<String>>| {
        items
            .map(|items| {
                items
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default()
    };
    let dependency_edges = graph
        .dependencies
        .get(&module.key)
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|target| {
            let edge = (module.key.clone(), target.clone());
            MapEdge {
                source: module.key.clone(),
                target: target.clone(),
                kind: "dependency".into(),
                layer_violation: map.is_layer_violation(&module.key, target),
                identity_backends: join(graph.dependency_provenance.get(&edge)),
                symbol_identities: join(graph.dependency_symbols.get(&edge)),
            }
        });
    let containment_edges = graph
        .containment_dependencies
        .get(&module.key)
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|target| MapEdge {
            source: module.key.clone(),
            target: target.clone(),
            kind: "containment".into(),
            layer_violation: false,
            identity_backends: String::new(),
            symbol_identities: String::new(),
        });
    dependency_edges.chain(containment_edges).collect()
}

fn layer_color(layer: &str) -> &'static str {
    match layer {
        "Entrypoint" => "#dcdcaa",
        "Interface" => "#569cd6",
        "Application" => "#d7ba7d",
        "Domain" => "#4ec9b0",
        "Infrastructure" => "#c586c0",
        "Tests" => "#9cdcfe",
        _ => "#808080",
    }
}
