//! The public-API inventory as typed rows.
use crate::measurement::Rows;
use crate::schema::{ApiContext, ApiDependency, ApiExport, ApiInventory, ApiItem, ApiRelationship};
use serde_json::Value;

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn optional(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn lines(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| item.as_str().map_or_else(|| item.to_string(), Into::into))
        .collect::<Vec<_>>()
        .join("\n")
}

fn path(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("::")
}

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    let summary = &data["summary"];
    let contexts = data["contexts"].as_array().cloned().unwrap_or_default();
    rows.add(vec![ApiInventory {
        backend: text(&data["backend"]),
        status: text(&summary["status"]),
        item_count: summary["item_count"].as_u64(),
        observed_item_count: summary["observed_item_count"].as_u64().unwrap_or_default(),
        context_count: contexts.len() as u64,
        effective_target: optional(&data["scope"]["effective_target"]),
        bootstrap_inherited: optional(&data["experimental_provenance"]["bootstrap_inherited"]),
        failures: lines(&data["failures"]),
        limitations: lines(&data["limitations"]),
    }]);
    rows.add(contexts.iter().map(context).collect::<Vec<_>>());
    let backend = text(&data["backend"]);
    rows.add(
        data["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| ApiItem {
                backend: item["backend"]
                    .as_str()
                    .map_or_else(|| backend.clone(), Into::into),
                context_id: optional(&item["context_id"]),
                rustdoc_id: optional(&item["rustdoc_id"]),
                name: optional(&item["name"]),
                kind: optional(&item["kind"]),
                signature: optional(&item["signature"]),
                export_paths: item["export_paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(path)
                    .collect::<Vec<_>>()
                    .join("\n"),
                docs: optional(&item["definition_docs"]["text"]),
                standard_debug: optional(&item["standard_debug"]["status"]),
                origin: optional(&item["origin"]["status"]),
                source_path: optional(&item["source_attribution"]["span"]["filename"]),
                source_line: item["source_attribution"]["span"]["begin"][0].as_u64(),
            })
            .collect::<Vec<_>>(),
    );
    rows.add(
        data["exports"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|export| ApiExport {
                context_id: optional(&export["context_id"]),
                kind: text(&export["kind"]),
                source_id: optional(&export["use_id"]).or_else(|| optional(&export["owner_id"])),
                target_id: optional(&export["target_id"]),
                path: path(&export["path"]),
                is_glob: export["is_glob"].as_bool(),
                reexport_docs: optional(&export["reexport_docs"]),
            })
            .collect::<Vec<_>>(),
    );
    let mut dependencies = Vec::new();
    let mut relationships = Vec::new();
    for context in &contexts {
        let context_id = optional(&context["context_id"]);
        for dependency in context["inventory"]["public_dependencies"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let crate_id = dependency["crate_id"].as_u64().unwrap_or_default();
            let package = &dependency["provenance"]["binding"]["package"];
            dependencies.push(ApiDependency {
                context_id: context_id.clone(),
                crate_id,
                provenance: text(&dependency["provenance"]["status"]),
                package_name: optional(&package["name"]),
                package_version: optional(&package["version"]),
                referenced_paths: lines(&dependency["referenced_paths"]),
            });
            for relationship in dependency["relationships"].as_array().into_iter().flatten() {
                relationships.push(ApiRelationship {
                    context_id: context_id.clone(),
                    crate_id,
                    kind: text(&relationship["kind"]),
                    component: optional(&relationship["component"]),
                    detail: relationship.to_string(),
                });
            }
        }
    }
    rows.add(dependencies).add(relationships);
}

fn context(context: &Value) -> ApiContext {
    let artifact = &context["cargo_compilation_artifact"];
    let capture = &context["capture"];
    let inventory = &context["inventory"];
    let components = &inventory["components"];
    ApiContext {
        context_id: optional(&context["context_id"]),
        package_name: text(&context["package"]["name"]),
        package_version: text(&context["package"]["version"]),
        target_name: text(&context["cargo_target"]["name"]),
        status: text(&context["status"]),
        reason: optional(&context["reason"]),
        features: artifact["features"].as_array().map(|features| {
            features
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        }),
        debug_assertions: artifact["profile"]["debug_assertions"].as_bool(),
        rustdoc_target: optional(&context["rustdoc_target"]["triple"]),
        format_version: capture["format_version"].as_u64(),
        private_target_directory: optional(&capture["private_target_directory"]),
        output_reused_after_failure: capture["output_reused_after_failure"] == true,
        output_digest: optional(&capture["output_digest"]),
        inventory_complete: inventory["complete"].as_bool(),
        export_graph_complete: components["export_graph"]["complete"].as_bool(),
        dependency_joins_complete: components["dependency_package_joins"]["complete"].as_bool(),
        implementation_joins_complete: components["attached_implementation_joins"]["complete"]
            .as_bool(),
        limitations: lines(&inventory["limitations"]),
    }
}
