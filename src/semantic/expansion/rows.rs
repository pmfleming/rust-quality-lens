//! Source-expansion observations as typed rows.
use crate::measurement::Rows;
use crate::schema::{ExpansionSummary, GeneratedDeclaration, MacroExpansion};
use serde_json::Value;

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let optional = |value: &Value| value.as_str().map(String::from);
    let count = |value: &Value| value.as_u64().unwrap_or_default();
    let summary = &data["summary"];
    rows.add(vec![ExpansionSummary {
        backend: text(&data["backend"]),
        analyzer_version: optional(&data["analyzer_version"]),
        inventory_complete: summary["inventory_complete"] == true,
        observed_sites: count(&summary["observed_sites"]),
        expanded_sites: count(&summary["expanded_sites"]),
        response_complete: summary["response_complete"] == true,
        semantic_inventory_complete: summary["semantic_inventory_complete"] == true,
    }]);
    let mut expansions = Vec::new();
    let mut declarations = Vec::new();
    for expansion in data["expansions"].as_array().into_iter().flatten() {
        let source = &expansion["source"];
        let generated = &expansion["generated_syntax"];
        expansions.push(MacroExpansion {
            path: text(&source["path"]),
            line: count(&source["line"]),
            column_utf16: count(&source["column_utf16"]),
            package_name: text(&source["package_name"]),
            syntax_target: text(&source["syntax_target"]),
            module_key: text(&source["module_key"]),
            kind: text(&source["kind"]),
            macro_path: text(&source["macro_path"]),
            status: text(&expansion["status"]),
            backend_macro: optional(&expansion["backend_macro"]),
            expanded_source: optional(&expansion["expanded_source"]),
            parsed: generated["parsed"].as_bool(),
            reason: optional(&expansion["reason"]).or_else(|| optional(&generated["reason"])),
        });
        for declaration in generated["declarations"].as_array().into_iter().flatten() {
            declarations.push(GeneratedDeclaration {
                path: text(&source["path"]),
                line: count(&source["line"]),
                column_utf16: count(&source["column_utf16"]),
                kind: text(&declaration["kind"]),
                name: text(&declaration["name"]),
                start_byte: count(&declaration["start_byte"]),
                end_byte: count(&declaration["end_byte"]),
                observed_field_count: declaration["observed_field_count"].as_u64(),
            });
        }
    }
    rows.add(expansions).add(declarations);
}
