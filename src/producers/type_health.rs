//! Type pressure from declared types and their implementation blocks.
use crate::facts::{FileFacts, RunContext, TypeFact, TypeImplIndex};
use crate::measurement::{Produced, Rows, type_risk};
use crate::schema::{ScoreComponent, TypeHealth};
use crate::util::round2;

#[cfg(test)]
#[path = "type_health_tests.rs"]
mod tests;

pub(super) fn produce(context: &RunContext) -> Produced {
    let complete = context.type_confidence()["complete"] == true;
    let impls = context.type_impl_index();
    let mut components = Vec::new();
    let mut rows = context
        .source_facts
        .iter()
        .filter(|fact| fact.parse_status == "ok")
        .flat_map(|fact| fact.items.types.iter().map(move |ty| (fact, ty)))
        .map(|(fact, ty)| type_row(fact, ty, impls, complete, &mut components))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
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
    let mut output = Rows::default();
    output.add(rows).add(components);
    Produced::rows(output)
}

fn type_row(
    fact: &FileFacts,
    ty: &TypeFact,
    impls: &TypeImplIndex,
    complete: bool,
    components: &mut Vec<ScoreComponent>,
) -> TypeHealth {
    let summary = impls.get(fact, &ty.qualified_name);
    let methods = summary.map_or(0, |item| item.method_count);
    let blocks = summary.map_or(0, |item| item.block_count);
    let files = summary
        .into_iter()
        .flat_map(|item| item.files.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let (risk, signals) = if complete {
        let (risk, signals, scored) = type_risk(ty, methods, blocks, files.len());
        components.extend(
            scored
                .iter()
                .map(|component| component.row(&ty.path, &ty.qualified_name)),
        );
        (Some(risk), signals)
    } else {
        (
            None,
            vec![
                "incomplete type/impl inventory; only resolved source observations are shown"
                    .to_string(),
            ],
        )
    };
    TypeHealth {
        backend: "syntax".into(),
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
    }
}
