use std::collections::BTreeMap;

use crate::facts::TypeFact;
use crate::util::{over_free, round2};

#[derive(serde::Serialize)]
pub(crate) struct TypeScoreComponent {
    signal: &'static str,
    raw: TypeScoreInput,
    contribution: f64,
}

impl TypeScoreComponent {
    /// Score-component row for `subject` (implementation spread counts files).
    pub(crate) fn row(&self, path: &str, subject: &str) -> crate::schema::ScoreComponent {
        crate::schema::ScoreComponent {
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

pub(crate) fn type_risk(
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

const ESCAPE_CALIBRATIONS: &[(&str, &str, f64)] = &[
    ("unsafe_block", "unsafe block", 10.0),
    ("unsafe_fn", "unsafe fn", 10.0),
    ("unsafe_impl", "unsafe impl", 10.0),
    ("unsafe_trait", "unsafe trait", 10.0),
    ("extern_block", "extern block", 8.0),
    ("extern_fn", "extern fn", 7.0),
    ("static_mut", "mutable static", 14.0),
    ("union", "union", 12.0),
    ("raw_borrow", "raw borrow", 6.0),
    ("asm_macro", "inline assembly", 14.0),
    ("transmute", "transmute", 12.0),
    ("maybe_uninit", "MaybeUninit", 5.0),
    ("deref_impl", "Deref impl", 4.0),
    ("deref_mut_impl", "DerefMut impl", 5.0),
    ("glob_import", "glob import", 2.0),
    ("container_ref_return", "container ref return", 3.0),
    ("repr_escape", "layout repr", 5.0),
    ("linkage_escape", "linkage attribute", 8.0),
    ("clippy_suppression", "Clippy suppression", 3.0),
    ("lint_suppression", "lint suppression", 2.0),
];

pub(crate) fn escape_weights() -> BTreeMap<&'static str, f64> {
    ESCAPE_CALIBRATIONS
        .iter()
        .map(|(key, _, weight)| (*key, *weight))
        .collect()
}

pub(crate) fn escape_labels() -> BTreeMap<&'static str, &'static str> {
    let mut labels = ESCAPE_CALIBRATIONS
        .iter()
        .map(|(key, label, _)| (*key, *label))
        .collect::<BTreeMap<_, _>>();
    labels.insert("unsafe_api", "raw-memory API (unscored)");
    labels
}
