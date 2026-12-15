//! Module locality and observed-reuse leverage from the dependency graph.
use crate::facts::{ModuleGraph, ModuleInfo, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::{Leverage, Locality, ScoreComponent};
use crate::store::Table;
use crate::util::{normalize_slashes, round2};

pub(super) fn locality(context: &RunContext) -> Produced {
    per_module(
        context,
        |module, identity, (outbound, inbound), components| {
            let outbound_free = if module.is_entrypoint { 8 } else { 5 };
            let outbound_excess = outbound.saturating_sub(outbound_free);
            let inbound_excess = inbound.saturating_sub(12);
            let risk = ((outbound_excess * 3) as f64 + inbound_excess as f64 * 0.75).min(100.0);
            let signals = if risk > 0.0 {
                "dependency spread"
            } else if module.is_entrypoint {
                "entrypoint orchestration"
            } else {
                "stable"
            };
            components.push(identity.component(
                "locality",
                "outbound_over_allowance",
                outbound_excess as f64,
                (outbound_excess * 3) as f64,
            ));
            components.push(identity.component(
                "locality",
                "inbound_over_12",
                inbound_excess as f64,
                round2(inbound_excess as f64 * 0.75),
            ));
            Locality {
                module_key: identity.module_key,
                module_id: identity.module_id,
                package_name: identity.package_name,
                target_name: identity.target_name,
                identity_backend: identity.identity_backend,
                path: identity.path,
                target_kind: identity.target_kind,
                entrypoint_kind: identity.entrypoint_kind,
                is_entrypoint: identity.is_entrypoint,
                layer: identity.layer,
                dependency_identity_backends: identity.dependency_identity_backends,
                outbound_dependencies: outbound,
                inbound_dependencies: inbound,
                locality_risk: round2(risk),
                locality_score: round2(100.0 - risk),
                signals: signals.into(),
                code_class: module.code_class.into(),
            }
        },
    )
}

pub(super) fn leverage(context: &RunContext) -> Produced {
    per_module(
        context,
        |module, identity, (outbound, inbound), components| {
            let outbound_weight = if module.is_entrypoint { 1.5 } else { 3.0 };
            let outbound_pressure = outbound as f64 * outbound_weight;
            let score = (68.0 + inbound as f64 * 2.5 - outbound_pressure).clamp(0.0, 100.0);
            let leverage_score = (inbound as f64 * 10.0).min(100.0);
            components.push(identity.component(
                "leverage:observed-reuse",
                "distinct_consumers",
                inbound as f64,
                leverage_score,
            ));
            // The original component names describe the pressure complement.
            components.push(identity.component("leverage", "base", 68.0, 68.0));
            components.push(identity.component(
                "leverage",
                "inbound_reach",
                inbound as f64,
                round2(inbound as f64 * 2.5),
            ));
            components.push(identity.component(
                "leverage",
                "outbound_pressure",
                outbound as f64,
                round2(-outbound_pressure),
            ));
            Leverage {
                module_key: identity.module_key,
                module_id: identity.module_id,
                package_name: identity.package_name,
                target_name: identity.target_name,
                identity_backend: identity.identity_backend,
                path: identity.path,
                target_kind: identity.target_kind,
                entrypoint_kind: identity.entrypoint_kind,
                is_entrypoint: identity.is_entrypoint,
                layer: identity.layer,
                dependency_identity_backends: identity.dependency_identity_backends,
                reach: inbound,
                outbound_dependencies: outbound,
                leverage_score,
                leverage_model: "observed-reuse-v2".into(),
                public_surface: module.public_api_count,
                implementation_lines: module.source_nonblank_line_count,
                pressure_score: round2(100.0 - score),
                signals: if inbound == 0 {
                    "no observed consumers"
                } else {
                    "observed reuse"
                }
                .into(),
            }
        },
    )
}

/// One row per module, built from its identity and dependency counts
/// (outbound, inbound), with the score components that explain it.
fn per_module<T: Table>(
    context: &RunContext,
    row: impl Fn(&ModuleInfo, Identity, (usize, usize), &mut Vec<ScoreComponent>) -> T,
) -> Produced {
    let graph = context.module_graph();
    let mut rows = Vec::new();
    let mut components = Vec::new();
    for module in graph.modules.values() {
        let counts = graph.dependency_counts(&module.key);
        rows.push(row(
            module,
            Identity::of(graph, module),
            counts,
            &mut components,
        ));
    }
    let mut output = Rows::default();
    output.add(rows).add(components);
    Produced::rows(output)
}

/// Module identity shared by locality and leverage rows.
struct Identity {
    module_key: String,
    module_id: String,
    package_name: String,
    target_name: String,
    identity_backend: String,
    path: String,
    target_kind: String,
    entrypoint_kind: Option<String>,
    is_entrypoint: bool,
    layer: String,
    dependency_identity_backends: String,
}

impl Identity {
    fn of(graph: &ModuleGraph, module: &ModuleInfo) -> Self {
        Self {
            module_key: module.module_key.clone(),
            module_id: module.key.clone(),
            package_name: module.package_name.clone(),
            target_name: module.target_name.clone(),
            identity_backend: module.identity_backend.clone(),
            path: normalize_slashes(&module.path),
            target_kind: module.target_kind.clone(),
            entrypoint_kind: module.entrypoint_kind.clone(),
            is_entrypoint: module.is_entrypoint,
            layer: module.layer().into(),
            dependency_identity_backends: dependency_identity_backends(graph, &module.key)
                .join(","),
        }
    }

    fn component(&self, kind: &str, signal: &str, raw: f64, contribution: f64) -> ScoreComponent {
        ScoreComponent {
            kind: kind.into(),
            path: self.path.clone(),
            subject: self.module_id.clone(),
            signal: signal.into(),
            raw,
            contribution,
        }
    }
}

fn dependency_identity_backends<'a>(graph: &'a ModuleGraph, source: &str) -> Vec<&'a str> {
    graph
        .dependency_provenance
        .iter()
        .filter(|((edge_source, _), _)| edge_source == source)
        .flat_map(|(_, backends)| backends.iter().map(String::as_str))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}
