use std::collections::BTreeMap;

use crate::facts::{FileFacts, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::{EscapeCount, EscapeHatch, EscapeLocation, ScoreComponent};
use crate::util::{normalize_slashes, round2};

#[derive(Default)]
struct EscapeRows {
    files: Vec<EscapeHatch>,
    counts: Vec<EscapeCount>,
    locations: Vec<EscapeLocation>,
    components: Vec<ScoreComponent>,
}

pub(super) fn produce(context: &RunContext) -> Produced {
    let weights = escape_weights();
    let labels = escape_labels();
    let mut rows = EscapeRows::default();
    for fact in context.source_facts.iter() {
        escape_rows(fact, &weights, &labels, &mut rows);
    }
    rows.files.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.total_count.cmp(&a.total_count))
            .then_with(|| a.module_key.cmp(&b.module_key))
    });
    let mut output = Rows::default();
    output
        .add(rows.files)
        .add(rows.counts)
        .add(rows.locations)
        .add(rows.components);
    Produced::rows(output)
}

fn escape_rows(
    fact: &FileFacts,
    weights: &BTreeMap<&'static str, f64>,
    labels: &BTreeMap<&'static str, &'static str>,
    rows: &mut EscapeRows,
) {
    let counts = normalized_escape_counts(fact, weights);
    let total_count: usize = counts.values().sum();
    if total_count == 0 {
        return;
    }
    let path = normalize_slashes(&fact.path);
    let scoring_counts = scoring_escape_counts(&counts);
    for (kind, count) in &counts {
        rows.counts.push(EscapeCount {
            path: path.clone(),
            kind: kind.clone(),
            count: *count,
            scoring: scoring_counts.get(kind).is_some_and(|scored| *scored > 0),
        });
    }
    for location in &fact.escapes.escape_locations {
        if let Some(label) = labels.get(location.kind.as_str()) {
            rows.locations.push(EscapeLocation {
                path: path.clone(),
                kind: location.kind.clone(),
                label: (*label).into(),
                line: location.line,
            });
        }
    }
    for (kind, count) in scoring_counts.iter().filter(|(_, count)| **count > 0) {
        rows.components.push(ScoreComponent {
            kind: "escape".into(),
            path: path.clone(),
            subject: path.clone(),
            signal: kind.clone(),
            raw: *count as f64,
            contribution: round2(*count as f64 * weights[kind.as_str()]),
        });
    }
    rows.files
        .push(hatch_row(fact, &counts, &scoring_counts, weights, labels));
}

/// A file's totals, with its escape kinds counted in groups.
fn hatch_row(
    fact: &FileFacts,
    counts: &BTreeMap<String, usize>,
    scoring_counts: &BTreeMap<String, usize>,
    weights: &BTreeMap<&'static str, f64>,
    labels: &BTreeMap<&'static str, &'static str>,
) -> EscapeHatch {
    let total = |keys: &[&str]| keys.iter().map(|key| count(counts, key)).sum();
    let allow_count = total(&["lint_suppression", "clippy_suppression"]);
    EscapeHatch {
        path: normalize_slashes(&fact.path),
        module_key: fact.module_key.clone(),
        module_id: fact.module_id.clone(),
        package_name: fact.package_name.clone(),
        target_name: fact.target_name.clone(),
        score: escape_score(scoring_counts, weights),
        total_count: counts.values().sum(),
        unsafe_count: total(&["unsafe_block", "unsafe_fn", "unsafe_impl", "unsafe_trait"]),
        ffi_count: total(&["extern_block", "extern_fn"]),
        global_mutability_count: count(counts, "static_mut"),
        raw_memory_count: total(&[
            "union",
            "raw_borrow",
            "asm_macro",
            "transmute",
            "maybe_uninit",
            "unsafe_api",
        ]),
        deref_coercion_count: total(&["deref_impl", "deref_mut_impl"]),
        glob_import_count: count(counts, "glob_import"),
        container_ref_return_count: count(counts, "container_ref_return"),
        layout_linkage_count: total(&["repr_escape", "linkage_escape"]),
        clippy_suppression_count: count(counts, "clippy_suppression"),
        lint_suppression_count: count(counts, "lint_suppression"),
        allow_attribute_count: allow_count,
        signals: escape_signals(counts, labels, allow_count).join(","),
    }
}

fn normalized_escape_counts(
    fact: &FileFacts,
    weights: &BTreeMap<&'static str, f64>,
) -> BTreeMap<String, usize> {
    let mut counts = fact.escapes.escape_counts.clone();
    for key in weights.keys() {
        counts.entry((*key).to_string()).or_default();
    }
    counts
}

fn scoring_escape_counts(counts: &BTreeMap<String, usize>) -> BTreeMap<String, usize> {
    let weights = escape_weights();
    let mut scoring_counts = counts
        .iter()
        .filter(|(key, _)| weights.contains_key(key.as_str()))
        .map(|(key, count)| (key.clone(), *count))
        .collect::<BTreeMap<_, _>>();
    if count(&scoring_counts, "clippy_suppression") > 0 {
        scoring_counts.insert("lint_suppression".to_string(), 0);
    }
    scoring_counts
}

fn escape_score(
    scoring_counts: &BTreeMap<String, usize>,
    weights: &BTreeMap<&'static str, f64>,
) -> f64 {
    round2(
        scoring_counts
            .iter()
            .map(|(key, count)| *count as f64 * weights[key.as_str()])
            .sum(),
    )
}

fn escape_signals(
    counts: &BTreeMap<String, usize>,
    labels: &BTreeMap<&'static str, &'static str>,
    allow_count: usize,
) -> Vec<String> {
    let mut signals = counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(key, count)| {
            format!(
                "{} {}",
                labels.get(key.as_str()).unwrap_or(&key.as_str()),
                count
            )
        })
        .collect::<Vec<_>>();
    if allow_count > 0 {
        signals.push(format!("allow/expect attributes {allow_count}"));
    }
    if signals.is_empty() {
        signals.push("stable".to_string());
    }
    signals
}

fn count(counts: &BTreeMap<String, usize>, key: &str) -> usize {
    counts.get(key).copied().unwrap_or(0)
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

fn escape_weights() -> BTreeMap<&'static str, f64> {
    ESCAPE_CALIBRATIONS
        .iter()
        .map(|(key, _, weight)| (*key, *weight))
        .collect()
}

fn escape_labels() -> BTreeMap<&'static str, &'static str> {
    let mut labels = ESCAPE_CALIBRATIONS
        .iter()
        .map(|(key, label, _)| (*key, *label))
        .collect::<BTreeMap<_, _>>();
    labels.insert("unsafe_api", "raw-memory API (unscored)");
    labels
}

#[cfg(test)]
mod tests {
    use super::{escape_labels, escape_weights, hatch_row, scoring_escape_counts};
    use crate::facts::FileFacts;
    use std::collections::BTreeMap;

    #[test]
    fn new_raw_memory_apis_are_visible_without_changing_scores() {
        let counts = BTreeMap::from([("unsafe_api".to_string(), 3)]);
        let scoring = scoring_escape_counts(&counts);
        assert!(!scoring.contains_key("unsafe_api"));
        let fact = FileFacts::test_fact("src/lib.rs", "lib");
        let row = hatch_row(
            &fact,
            &counts,
            &scoring,
            &escape_weights(),
            &escape_labels(),
        );
        assert_eq!(row.raw_memory_count, 3);
        assert_eq!(row.score, 0.0);
    }
}
