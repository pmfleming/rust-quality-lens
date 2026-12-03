//! The public-API inventory as typed rows.
use crate::measurement::Rows;
use crate::measurement::field::{each, joined, lines, optional, text};
use crate::schema::{ApiContext, ApiDependency, ApiExport, ApiInventory, ApiItem, ApiRelationship};
use serde_json::Value;

fn path(value: &Value) -> String {
    joined(value, "::")
}

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    let contexts = data["contexts"].as_array().cloned().unwrap_or_default();
    let backend = text(&data["backend"]);
    rows.add(vec![inventory(data, contexts.len())])
        .add(contexts.iter().map(context).collect::<Vec<_>>())
        .add(
            each(&data["items"])
                .map(|row| item(row, &backend))
                .collect::<Vec<_>>(),
        )
        .add(each(&data["exports"]).map(export).collect::<Vec<_>>());
    let mut dependencies = Vec::new();
    let mut relationships = Vec::new();
    for context in &contexts {
        let context_id = optional(&context["context_id"]);
        for dependency in each(&context["inventory"]["public_dependencies"]) {
            let row = public_dependency(context_id.clone(), dependency);
            relationships.extend(each(&dependency["relationships"]).map(|relationship| {
                ApiRelationship {
                    context_id: context_id.clone(),
                    crate_id: row.crate_id,
                    kind: text(&relationship["kind"]),
                    component: optional(&relationship["component"]),
                    detail: relationship.to_string(),
                }
            }));
            dependencies.push(row);
        }
    }
    rows.add(dependencies).add(relationships);
}

fn inventory(data: &Value, context_count: usize) -> ApiInventory {
    let summary = &data["summary"];
    ApiInventory {
        backend: text(&data["backend"]),
        status: text(&summary["status"]),
        item_count: summary["item_count"].as_u64(),
        observed_item_count: summary["observed_item_count"].as_u64().unwrap_or_default(),
        context_count: context_count as u64,
        effective_target: optional(&data["scope"]["effective_target"]),
        bootstrap_inherited: optional(&data["experimental_provenance"]["bootstrap_inherited"]),
        failures: lines(&data["failures"]),
        limitations: lines(&data["limitations"]),
    }
}

fn item(item: &Value, backend: &str) -> ApiItem {
    let span = &item["source_attribution"]["span"];
    ApiItem {
        backend: item["backend"].as_str().unwrap_or(backend).into(),
        context_id: optional(&item["context_id"]),
        rustdoc_id: optional(&item["rustdoc_id"]),
        name: optional(&item["name"]),
        kind: optional(&item["kind"]),
        signature: optional(&item["signature"]),
        export_paths: each(&item["export_paths"])
            .map(path)
            .collect::<Vec<_>>()
            .join("\n"),
        docs: optional(&item["definition_docs"]["text"]),
        standard_debug: optional(&item["standard_debug"]["status"]),
        origin: optional(&item["origin"]["status"]),
        source_path: optional(&span["filename"]),
        source_line: span["begin"][0].as_u64(),
    }
}

fn export(export: &Value) -> ApiExport {
    ApiExport {
        context_id: optional(&export["context_id"]),
        kind: text(&export["kind"]),
        source_id: optional(&export["use_id"]).or_else(|| optional(&export["owner_id"])),
        target_id: optional(&export["target_id"]),
        path: path(&export["path"]),
        is_glob: export["is_glob"].as_bool(),
        reexport_docs: optional(&export["reexport_docs"]),
    }
}

fn public_dependency(context_id: Option<String>, dependency: &Value) -> ApiDependency {
    let package = &dependency["provenance"]["binding"]["package"];
    ApiDependency {
        context_id,
        crate_id: dependency["crate_id"].as_u64().unwrap_or_default(),
        provenance: text(&dependency["provenance"]["status"]),
        package_name: optional(&package["name"]),
        package_version: optional(&package["version"]),
        referenced_paths: lines(&dependency["referenced_paths"]),
    }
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
