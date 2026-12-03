//! Authored observations, not compiler-resolved effective lint levels.
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Meta};

use crate::config::LensConfig;
use crate::util::project_relative_path;

pub(super) fn inventory(config: &LensConfig, paths: &[PathBuf]) -> Value {
    let mut records = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        match fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|source| syn::parse_file(&source).map_err(|error| error.to_string()))
        {
            Ok(file) => {
                let mut visitor = Overrides {
                    path: project_relative_path(&config.project_root, path),
                    records: &mut records,
                };
                visitor.visit_file(&file);
            }
            Err(error) => errors.push(
                json!({"path": project_relative_path(&config.project_root, path), "reason": error}),
            ),
        }
    }
    json!({"inventory_scope": "authored_lint_attributes_in_configured_source_roots", "cfg_evaluated": false,
        "macro_expansion_audited": false, "group_membership_evaluated": false, "effective_per_item_levels_known": false,
        "source_file_count": paths.len(), "records": records, "input_errors": errors,
        "limitations": ["Observations are not proof an attribute was active or affected a selected lint.",
            "Cargo-selected sources outside configured source_roots and generated/dependency suppression sites are not inventoried.",
            "Local allow/expect may intentionally suppress diagnostics; successful execution is not unsuppressed guide conformance."]})
}

struct Overrides<'a> {
    path: String,
    records: &'a mut Vec<Value>,
}
impl<'ast> Visit<'ast> for Overrides<'_> {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.meta(&attr.meta, attr, false);
    }
}
impl Overrides<'_> {
    fn meta(&mut self, meta: &Meta, attr: &Attribute, conditional: bool) {
        let Meta::List(list) = meta else { return };
        let Ok(nested) = list
            .parse_args_with(syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated)
        else {
            return;
        };
        if list.path.is_ident("cfg_attr") {
            for child in nested.iter().skip(1) {
                self.meta(child, attr, true);
            }
            return;
        }
        let level = path_name(&list.path);
        if !["allow", "expect", "warn", "deny", "forbid"].contains(&level.as_str()) {
            return;
        }
        let lints = nested
            .iter()
            .filter_map(|meta| match meta {
                Meta::Path(path) => Some(path_name(path)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let reason = nested.iter().find_map(reason);
        self.records.push(json!({"path": self.path, "line": attr.span().start().line,
            "column": attr.span().start().column + 1, "level": level, "lints": lints,
            "reason": reason, "conditional": conditional, "raw_attribute": attr.span().source_text()}));
    }
}

/// The path as authored, without whitespace: `clippy::dbg_macro`.
fn path_name(path: &syn::Path) -> String {
    let text = path.span().source_text().unwrap_or_default();
    text.split_whitespace().collect()
}
fn reason(meta: &Meta) -> Option<String> {
    let Meta::NameValue(value) = meta else {
        return None;
    };
    if !value.path.is_ident("reason") {
        return None;
    }
    let syn::Expr::Lit(literal) = &value.value else {
        return None;
    };
    let syn::Lit::Str(value) = &literal.lit else {
        return None;
    };
    Some(value.value())
}
