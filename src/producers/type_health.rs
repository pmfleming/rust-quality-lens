//! Type pressure from declared types and their implementation blocks.
use serde_json::{Value, json};

use crate::config::{LensConfig, TypeInventory};
use crate::facts::{FileFacts, RunContext, TypeFact, TypeImplIndex};
use crate::measurement::{Produced, Rows};
use crate::schema::{ScoreComponent, TypeHealth};
use crate::util::round2;

fn over_free(value: f64, free: f64, weight: f64, cap: f64) -> f64 {
    ((value - free).max(0.0) * weight).min(cap)
}

mod rustdoc;
#[cfg(test)]
#[path = "type_health_tests.rs"]
mod tests;

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Produced {
    if config.type_inventory == TypeInventory::Rustdoc {
        return produce_rustdoc(config, context);
    }
    let complete = context.type_confidence()["complete"] == true;
    let mut builder = Builder::default();
    for (fact, ty) in syntax_types(context.source_facts.iter()) {
        builder.syntax_row(fact, ty, context.type_impl_index(), complete);
    }
    Produced::rows(builder.finish())
}

fn syntax_types<'a>(
    facts: impl Iterator<Item = &'a FileFacts>,
) -> impl Iterator<Item = (&'a FileFacts, &'a TypeFact)> {
    facts
        .filter(|fact| fact.parse_status == "ok")
        .flat_map(|fact| fact.items.types.iter().map(move |ty| (fact, ty)))
}

/// rustdoc rows for library files; syntax rows for everything rustdoc does
/// not see (other targets, function-body and cfg(test) types).
fn produce_rustdoc(config: &LensConfig, context: &RunContext) -> Produced {
    let inventory = rustdoc::capture(config, context);
    let syntax = context.type_confidence();
    let unsupported = uncovered_limitations(context, &inventory, &syntax);
    let complete = inventory.failures.is_empty()
        && unsupported.is_empty()
        && context.snapshot.fingerprint["complete"] == true;
    let rows = rustdoc_rows(context, &inventory, complete);
    let confidence = json!({
        "complete": complete, "partial": !complete,
        "confidence_scope": "rustdoc_types_and_impls_with_syntax_fallback",
        "inventory_scope": "library targets after macro expansion, derives and cfg(doc); other types from authored syntax",
        "required_inputs": ["rustdoc_json_private_items", "rust_syntax_facts"],
        "observed_inputs": {
            "rustdoc_types": inventory.types.len(),
            "rustdoc_library_files": inventory.covered_files.len(),
            "syntax_fallback_files": rustdoc::uncovered(&context.source_facts, &inventory).len(),
            "rustdoc_format_version": rustdoc::FORMAT_VERSION,
        },
        "missing_input": inventory.failures,
        "stale_input": Vec::<Value>::new(),
        "unsupported_pattern": unsupported,
    });
    Produced::rows_with_confidence(rows, confidence)
}

/// Syntax limitations outside the files rustdoc covered: inside them, rustdoc
/// resolved macros and attributes.
fn uncovered_limitations(
    context: &RunContext,
    inventory: &rustdoc::Inventory,
    syntax: &Value,
) -> Vec<Value> {
    let covered = context
        .source_facts
        .iter()
        .filter(|fact| rustdoc::is_covered(fact, inventory))
        .map(|fact| fact.path.as_str())
        .collect::<Vec<_>>();
    let outside = |reason: &&Value| {
        let reason = reason.as_str().unwrap_or_default();
        !covered.iter().any(|path| reason.starts_with(path))
    };
    let reasons = syntax["unsupported_pattern"]
        .as_array()
        .into_iter()
        .flatten();
    reasons.filter(outside).cloned().collect()
}

/// A row per rustdoc-observed type, then per syntax type rustdoc did not see.
fn rustdoc_rows(context: &RunContext, inventory: &rustdoc::Inventory, complete: bool) -> Rows {
    let mut builder = Builder::default();
    for doc_type in &inventory.types {
        let fact = context
            .source_facts
            .iter()
            .find(|fact| fact.path == doc_type.fact.path);
        if let Some(fact) = fact {
            let files = doc_type
                .impl_files
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let counts = (doc_type.method_count, doc_type.impl_blocks, &files[..]);
            builder.row(fact, &doc_type.fact, counts, complete, "rustdoc-json");
        }
    }
    for (fact, ty) in syntax_types(context.source_facts.iter()) {
        let observed = inventory.types.iter().any(|doc| {
            doc.fact.path == ty.path
                && doc.fact.type_name == ty.type_name
                && doc.fact.line == ty.line
        });
        if !observed {
            builder.syntax_row(fact, ty, context.type_impl_index(), complete);
        }
    }
    builder.finish()
}

#[derive(Default)]
struct Builder {
    rows: Vec<TypeHealth>,
    components: Vec<ScoreComponent>,
}

impl Builder {
    fn syntax_row(
        &mut self,
        fact: &FileFacts,
        ty: &TypeFact,
        impls: &TypeImplIndex,
        complete: bool,
    ) {
        let summary = impls.get(fact, &ty.qualified_name);
        let files = summary
            .into_iter()
            .flat_map(|item| item.files.iter().map(String::as_str))
            .collect::<Vec<_>>();
        let counts = (
            summary.map_or(0, |item| item.method_count),
            summary.map_or(0, |item| item.block_count),
            &files[..],
        );
        self.row(fact, ty, counts, complete, "syntax");
    }

    fn row(
        &mut self,
        fact: &FileFacts,
        ty: &TypeFact,
        (methods, blocks, files): (usize, usize, &[&str]),
        complete: bool,
        backend: &str,
    ) {
        let (risk, signals) = if complete {
            let (risk, signals, scored) = type_risk(ty, methods, blocks, files.len());
            self.components.extend(
                scored
                    .iter()
                    .map(|component| component.row(&ty.path, &ty.qualified_name)),
            );
            (Some(risk), signals)
        } else {
            (
                None,
                vec![
                    "incomplete type/impl inventory; only resolved observations are shown"
                        .to_string(),
                ],
            )
        };
        self.rows.push(TypeHealth {
            backend: backend.into(),
            type_name: ty.type_name.clone(),
            qualified_name: ty.qualified_name.clone(),
            module_key: ty.module_key.clone(),
            module_id: fact.module_id.clone(),
            package_name: fact.package_name.clone(),
            target_name: fact.target_name.clone(),
            path: ty.path.clone(),
            line: ty.line,
            kind: ty.kind.clone(),
            shape: ty.shape.clone(),
            field_count: ty.field_count,
            variant_count: ty.variant_count,
            variant_field_count: ty.variant_field_count,
            declaration_span: ty.declaration_span,
            method_count: complete.then_some(methods),
            impl_block_count: complete.then_some(blocks),
            impl_file_count: complete.then_some(files.len()),
            observed_method_count: methods,
            observed_impl_block_count: blocks,
            observed_impl_file_count: files.len(),
            impl_files: files.join(","),
            structural_risk: risk,
            structural_score: risk.map(|risk| round2(100.0 - risk)),
            signals: signals.join(","),
        });
    }

    fn finish(mut self) -> Rows {
        self.rows.sort_by(|a, b| {
            b.structural_risk
                .unwrap_or(-1.0)
                .total_cmp(&a.structural_risk.unwrap_or(-1.0))
                .then_with(|| b.observed_method_count.cmp(&a.observed_method_count))
                .then_with(|| b.field_count.cmp(&a.field_count))
                .then_with(|| {
                    (
                        &a.package_name,
                        &a.target_name,
                        &a.qualified_name,
                        &a.path,
                        a.line,
                    )
                        .cmp(&(
                            &b.package_name,
                            &b.target_name,
                            &b.qualified_name,
                            &b.path,
                            b.line,
                        ))
                })
        });
        let mut rows = Rows::default();
        rows.add(self.rows).add(self.components);
        rows
    }
}

#[derive(serde::Serialize)]
struct TypeScoreComponent {
    signal: &'static str,
    raw: TypeScoreInput,
    contribution: f64,
}

impl TypeScoreComponent {
    /// Score-component row for `subject` (implementation spread counts files).
    fn row(&self, path: &str, subject: &str) -> ScoreComponent {
        ScoreComponent {
            kind: "type".into(),
            path: path.into(),
            subject: subject.into(),
            signal: self.signal.into(),
            raw: match self.raw {
                TypeScoreInput::Count(count) => count as f64,
                TypeScoreInput::ImplSpread { files, .. } => files as f64,
            },
            contribution: self.contribution,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum TypeScoreInput {
    Count(usize),
    ImplSpread { files: usize, blocks: usize },
}

fn type_risk(
    ty: &TypeFact,
    method_count: usize,
    impl_block_count: usize,
    impl_file_count: usize,
) -> (f64, Vec<String>, Vec<TypeScoreComponent>) {
    let field_pressure = over_free(ty.field_count as f64, 8.0, 2.5, 35.0);
    let variant_pressure = over_free(ty.variant_count as f64, 8.0, 1.8, 28.0);
    let payload_pressure = over_free(ty.variant_field_count as f64, 10.0, 1.4, 18.0);
    let method_pressure = over_free(method_count as f64, 12.0, 0.85, 32.0);
    let impl_pressure = ((impl_file_count.saturating_sub(2) as f64 * 4.5)
        + (impl_block_count.saturating_sub(4) as f64 * 1.2))
        .min(24.0);
    let declaration_pressure = over_free(ty.declaration_span as f64, 30.0, 0.35, 12.0);
    let risk = round2(
        (field_pressure
            + variant_pressure
            + payload_pressure
            + method_pressure
            + impl_pressure
            + declaration_pressure)
            .clamp(0.0, 100.0),
    );
    (
        risk,
        type_signals(ty, method_count, impl_block_count, impl_file_count),
        vec![
            TypeScoreComponent {
                signal: "fields_over_8",
                raw: TypeScoreInput::Count(ty.field_count),
                contribution: round2(field_pressure),
            },
            TypeScoreComponent {
                signal: "variants_over_8",
                raw: TypeScoreInput::Count(ty.variant_count),
                contribution: round2(variant_pressure),
            },
            TypeScoreComponent {
                signal: "variant_fields_over_10",
                raw: TypeScoreInput::Count(ty.variant_field_count),
                contribution: round2(payload_pressure),
            },
            TypeScoreComponent {
                signal: "methods_over_12",
                raw: TypeScoreInput::Count(method_count),
                contribution: round2(method_pressure),
            },
            TypeScoreComponent {
                signal: "impl_spread",
                raw: TypeScoreInput::ImplSpread {
                    files: impl_file_count,
                    blocks: impl_block_count,
                },
                contribution: round2(impl_pressure),
            },
            TypeScoreComponent {
                signal: "declaration_lines_over_30",
                raw: TypeScoreInput::Count(ty.declaration_span),
                contribution: round2(declaration_pressure),
            },
        ],
    )
}

fn type_signals(
    ty: &TypeFact,
    method_count: usize,
    impl_block_count: usize,
    impl_file_count: usize,
) -> Vec<String> {
    let mut signals = Vec::new();
    push_struct_signal(&mut signals, ty);
    if ty.variant_count >= 12 {
        signals.push(format!("large enum {} variants", ty.variant_count));
    }
    if ty.variant_field_count >= 12 {
        signals.push(format!(
            "enum payload surface {} fields",
            ty.variant_field_count
        ));
    }
    if method_count >= 20 {
        signals.push(format!("broad method surface {method_count}"));
    }
    if impl_file_count >= 4 {
        signals.push(format!("impl spread {impl_file_count} files"));
    }
    if impl_block_count >= 6 {
        signals.push(format!("many impl blocks {impl_block_count}"));
    }
    if ty.declaration_span >= 45 {
        signals.push(format!("large declaration {} lines", ty.declaration_span));
    }
    if signals.is_empty() {
        signals.push("stable".to_string());
    }
    signals
}

fn push_struct_signal(signals: &mut Vec<String>, ty: &TypeFact) {
    if ty.kind == "struct" && ty.shape == "tuple" && ty.field_count >= 8 {
        signals.push(format!("wide tuple struct {} fields", ty.field_count));
    } else if ty.kind == "struct" && ty.field_count >= 16 {
        signals.push(format!("wide struct {} fields", ty.field_count));
    }
    if ty.kind == "struct" && ty.shape == "unit" {
        signals.push("unit struct".to_string());
    }
}
