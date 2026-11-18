//! File and function hotspot scores from syntax facts.
use crate::facts::{FileFacts, FunctionFact, RunContext};
use crate::measurement::{Produced, Rows, percentile};
use crate::schema::{FunctionHotspot, Halstead, ModuleHotspot, ScoreComponent};
use crate::util::{normalize_slashes, round2};

pub(super) fn produce(context: &RunContext) -> Produced {
    let mut modules = Vec::new();
    let mut functions = Vec::new();
    let mut components = Vec::new();
    let mut halstead = Vec::new();
    for fact in context.source_facts.iter() {
        let mut sink = Sink {
            modules: &mut modules,
            functions: &mut functions,
            components: &mut components,
            halstead: &mut halstead,
        };
        hotspot_rows(fact, &mut sink);
    }
    let by_score = |left: Option<f64>, right: Option<f64>| {
        right
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&left.unwrap_or(f64::NEG_INFINITY))
    };
    modules.sort_by(|left, right| by_score(left.score, right.score));
    functions.sort_by(|left, right| by_score(left.score, right.score));
    let mut rows = Rows::default();
    rows.add(modules)
        .add(functions)
        .add(components)
        .add(halstead);
    Produced::rows(rows)
}

struct Sink<'a> {
    modules: &'a mut Vec<ModuleHotspot>,
    functions: &'a mut Vec<FunctionHotspot>,
    components: &'a mut Vec<ScoreComponent>,
    halstead: &'a mut Vec<Halstead>,
}

fn hotspot_rows(fact: &FileFacts, sink: &mut Sink<'_>) {
    if fact.parse_status != "ok" {
        if !fact.source_metrics_available {
            return;
        }
        sink.modules.push(partial_module_row(fact));
        if fact.syntax_backend == "tree-sitter-rust" {
            sink.functions.extend(
                fact.items
                    .functions
                    .iter()
                    .map(|function| function_row(fact, function, None)),
            );
        }
        return;
    }
    let module = module_row(fact);
    sink.components.extend(module_components(fact, &module));
    if let Some(metrics) = &fact.source.halstead {
        sink.halstead
            .push(Halstead::new("module", &module.path, &module.path, metrics));
    }
    sink.modules.push(module);
    for function in &fact.items.functions {
        let row = function_row(fact, function, Some(function_score(function)));
        sink.components.extend(function_components(function));
        if let Some(metrics) = &function.halstead {
            sink.halstead.push(Halstead::new(
                "function",
                &row.path,
                &row.qualified_name,
                metrics,
            ));
        }
        sink.functions.push(row);
    }
}

struct FunctionTerms {
    branch: f64,
    paths: f64,
    nesting: f64,
    size: f64,
}

const FUNCTION_SCALE: f64 = 1.12;

fn function_terms(function: &FunctionFact) -> FunctionTerms {
    FunctionTerms {
        branch: function.branch_pressure as f64 * 3.7,
        paths: function.path_pressure.saturating_sub(1) as f64 * 2.0,
        nesting: function.max_nesting_depth.saturating_sub(2) as f64 * 3.0,
        size: (function.source_line_count.saturating_sub(20) as f64 * 0.25).min(20.0),
    }
}

fn function_score(function: &FunctionFact) -> f64 {
    let terms = function_terms(function);
    round2((terms.branch + terms.paths + terms.nesting + terms.size) * FUNCTION_SCALE)
}

fn function_components(function: &FunctionFact) -> Vec<ScoreComponent> {
    let terms = function_terms(function);
    [
        ("branch_pressure", function.branch_pressure, terms.branch),
        ("path_pressure", function.path_pressure, terms.paths),
        (
            "nesting_depth_over_2",
            function.max_nesting_depth.saturating_sub(2),
            terms.nesting,
        ),
        (
            "lines_over_20",
            function.source_line_count.saturating_sub(20),
            terms.size,
        ),
    ]
    .into_iter()
    .map(|(signal, raw, term)| ScoreComponent {
        kind: "function".into(),
        path: normalize_slashes(&function.path),
        subject: function.qualified_name.clone(),
        signal: signal.into(),
        raw: raw as f64,
        contribution: round2(term * FUNCTION_SCALE),
    })
    .collect()
}

fn function_row(fact: &FileFacts, function: &FunctionFact, score: Option<f64>) -> FunctionHotspot {
    let measured = score.is_some();
    FunctionHotspot {
        path: normalize_slashes(&function.path),
        module_key: function.module_key.clone(),
        module_id: fact.module_id.clone(),
        package_name: fact.package_name.clone(),
        target_name: fact.target_name.clone(),
        identity_backend: fact.identity_backend.clone(),
        qualified_name: function.qualified_name.clone(),
        function_name: function.name.clone(),
        start_line: function.start_line,
        end_line: function.end_line,
        sloc: function.source_line_count,
        cyclomatic_complexity: function.cyclomatic_complexity,
        cognitive_complexity: function.cognitive_complexity,
        branch_pressure: measured.then_some(function.branch_pressure),
        path_pressure: measured.then_some(function.path_pressure),
        max_nesting_depth: measured.then_some(function.max_nesting_depth),
        score,
        risk_level: score
            .map_or("unknown", |score| risk_level(score, 19.15, 32.98, 80.08))
            .into(),
        signals: if measured {
            function_signals(function).join(",")
        } else {
            "tree-sitter-rust fallback".into()
        },
        syntax_backend: fact.syntax_backend.clone(),
    }
}

fn function_signals(function: &FunctionFact) -> Vec<&'static str> {
    let mut signals = Vec::new();
    if function.branch_pressure >= 8 {
        signals.push("branch pressure");
    }
    if function.max_nesting_depth >= 4 {
        signals.push("deep nesting");
    }
    if function.source_line_count >= 60 {
        signals.push("long function");
    }
    if signals.is_empty() {
        signals.push("stable");
    }
    signals
}

struct ModuleTerms {
    maximum: f64,
    p95: f64,
    mean: f64,
    size: f64,
}

fn module_terms(fact: &FileFacts) -> ModuleTerms {
    let mut scores = fact
        .items
        .functions
        .iter()
        .map(function_score)
        .collect::<Vec<_>>();
    scores.sort_by(f64::total_cmp);
    ModuleTerms {
        maximum: scores.last().copied().unwrap_or_default(),
        p95: percentile(&scores, 0.95),
        mean: if scores.is_empty() {
            0.0
        } else {
            scores.iter().sum::<f64>() / scores.len() as f64
        },
        size: (fact.source.source_nonblank_line_count as f64 / 10.0).min(20.0),
    }
}

fn module_components(fact: &FileFacts, module: &ModuleHotspot) -> Vec<ScoreComponent> {
    let terms = module_terms(fact);
    [
        ("max_function_score", terms.maximum, 0.55),
        ("p95_function_score", terms.p95, 0.25),
        ("mean_function_score", terms.mean, 0.10),
        ("module_size_pressure", terms.size, 0.50),
    ]
    .into_iter()
    .map(|(signal, raw, weight)| ScoreComponent {
        kind: "module".into(),
        path: module.path.clone(),
        subject: module.path.clone(),
        signal: signal.into(),
        raw: round2(raw),
        contribution: round2(raw * weight),
    })
    .collect()
}

struct Complexity {
    sum: usize,
    max: usize,
    average: Option<f64>,
}

fn complexity(functions: &[FunctionFact], metric: fn(&FunctionFact) -> usize) -> Complexity {
    let (sum, max) = functions
        .iter()
        .map(metric)
        .fold((0, 0), |(sum, max), value| (sum + value, max.max(value)));
    Complexity {
        sum,
        max,
        average: (!functions.is_empty()).then(|| round2(sum as f64 / functions.len() as f64)),
    }
}

fn module_row(fact: &FileFacts) -> ModuleHotspot {
    let terms = module_terms(fact);
    let sloc = fact.source.source_nonblank_line_count;
    let score =
        round2(terms.maximum * 0.55 + terms.p95 * 0.25 + terms.mean * 0.10 + terms.size * 0.50);
    let functions = &fact.items.functions;
    let cyclomatic = complexity(functions, |function| function.cyclomatic_complexity);
    let cognitive = complexity(functions, |function| function.cognitive_complexity);
    let mut row = base_module_row(fact);
    row.nom_fn = Some(fact.source.function_count);
    row.function_count = Some(functions.len());
    row.cyclomatic_sum = Some(cyclomatic.sum);
    row.cyclomatic_average = Some(cyclomatic.average.unwrap_or_default());
    row.cyclomatic_max = Some(cyclomatic.max);
    row.cognitive_sum = Some(cognitive.sum);
    row.cognitive_average = Some(cognitive.average.unwrap_or_default());
    row.cognitive_max = Some(cognitive.max);
    row.max_function_score = Some(round2(terms.maximum));
    row.p95_function_score = Some(round2(terms.p95));
    row.mean_function_score = Some(round2(terms.mean));
    row.score = Some(score);
    row.risk_level = risk_level(score, 67.30, 95.51, 139.94).into();
    row.signals = if sloc >= 250 || terms.maximum >= 60.0 {
        "watch"
    } else {
        "stable"
    }
    .into();
    row.complexity_density = Some(if sloc > 0 {
        round2(score / sloc as f64)
    } else {
        0.0
    });
    row
}

fn partial_module_row(fact: &FileFacts) -> ModuleHotspot {
    let recovered = fact.syntax_backend == "tree-sitter-rust";
    let functions = if recovered {
        fact.items.functions.as_slice()
    } else {
        &[]
    };
    let cyclomatic = complexity(functions, |function| function.cyclomatic_complexity);
    let cognitive = complexity(functions, |function| function.cognitive_complexity);
    let mut row = base_module_row(fact);
    if recovered {
        row.function_count = Some(functions.len());
        row.cyclomatic_sum = Some(cyclomatic.sum);
        row.cognitive_sum = Some(cognitive.sum);
    }
    row.cyclomatic_average = cyclomatic.average;
    row.cognitive_average = cognitive.average;
    row.cyclomatic_max = cyclomatic.average.map(|_| cyclomatic.max);
    row.cognitive_max = cognitive.average.map(|_| cognitive.max);
    row
}

/// A module row with identity and size; scores stay unknown until set.
fn base_module_row(fact: &FileFacts) -> ModuleHotspot {
    ModuleHotspot {
        path: normalize_slashes(&fact.path),
        module_key: fact.module_key.clone(),
        module_id: fact.module_id.clone(),
        package_name: fact.package_name.clone(),
        target_name: fact.target_name.clone(),
        identity_backend: fact.identity_backend.clone(),
        line_count: fact.source.source_line_count,
        sloc: fact.source.source_nonblank_line_count,
        cloc: fact.source.source_comment_line_count,
        nom_fn: None,
        function_count: None,
        cyclomatic_sum: None,
        cyclomatic_average: None,
        cyclomatic_max: None,
        cognitive_sum: None,
        cognitive_average: None,
        cognitive_max: None,
        max_function_score: None,
        p95_function_score: None,
        mean_function_score: None,
        score: None,
        size_score: round2((fact.source.source_nonblank_line_count as f64 / 10.0).min(20.0)),
        risk_level: "unknown".into(),
        signals: "syntax unavailable".into(),
        complexity_density: None,
        parse_status: fact.parse_status.clone(),
        syntax_backend: fact.syntax_backend.clone(),
        syntax_error_count: fact.syntax_error_count,
    }
}

fn risk_level(score: f64, watch: f64, high: f64, extreme: f64) -> &'static str {
    if score >= extreme {
        "extreme"
    } else if score >= high {
        "high"
    } else if score >= watch {
        "watch"
    } else {
        "normal"
    }
}
