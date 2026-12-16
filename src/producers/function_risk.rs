//! Function CRAP risk: cyclomatic complexity combined with fresh coverage.
use anyhow::Result;
use serde_json::json;
use std::path::Path;

use crate::evidence::InputStatus;
use crate::evidence::coverage::Lines;
use crate::facts::{FunctionFact, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::FunctionRisk;
use crate::store::Transaction;
use crate::util::{project_relative_path, round2};

pub(super) fn produce(
    root: &Path,
    context: &RunContext,
    evidence: &Transaction<'_>,
) -> Result<Produced> {
    let coverage = Lines::load(evidence, &context.snapshot.fingerprint)?;
    let functions = context
        .source_facts
        .iter()
        .filter(|fact| fact.parse_status == "ok")
        .flat_map(|fact| {
            fact.items
                .functions
                .iter()
                .map(|function| function_row(root, function, &fact.module_id, &coverage))
        })
        .collect::<Vec<_>>();
    let measured = functions
        .iter()
        .filter(|function| function.crap.is_some())
        .count();
    let complete = coverage.state.status == InputStatus::Available;
    let confidence = json!({
        "complete": complete,
        "partial": !complete,
        "confidence_scope": "function_complexity_and_coverage",
        "required_inputs": ["rust_syntax_facts", "fresh_coverage"],
        "observed_inputs": {
            "rust_function_count": functions.len(),
            "coverage_attributed_count": measured,
        },
        "missing_input": if complete { Vec::new() } else { vec![coverage.state.reason.clone().unwrap_or_else(|| "coverage is unavailable".into())] },
        "stale_input": [],
        "unsupported_pattern": [],
    });
    let mut rows = Rows::default();
    rows.add(functions);
    Ok(Produced::rows_with_confidence(rows, confidence))
}

fn function_row(
    root: &Path,
    function: &FunctionFact,
    module_id: &str,
    coverage: &Lines,
) -> FunctionRisk {
    let path = project_relative_path(root, &function.path);
    let nested = function
        .nested_item_lines
        .iter()
        .map(|span| span.start_line as u64..=span.end_line as u64)
        .collect::<Vec<_>>();
    let (executable, covered) = coverage.count(
        &path,
        function.start_line as u64..=function.end_line as u64,
        &nested,
    );
    let coverage_percent = (executable > 0).then(|| covered as f64 / executable as f64 * 100.0);
    let crap =
        coverage_percent.map(|coverage| crap_score(function.cyclomatic_complexity, coverage));
    FunctionRisk {
        qualified_name: function.qualified_name.clone(),
        module_key: function.module_key.clone(),
        module_id: module_id.into(),
        path,
        start_line: function.start_line,
        end_line: function.end_line,
        cyclomatic_complexity: function.cyclomatic_complexity,
        cognitive_complexity: function.cognitive_complexity,
        executable_lines: executable as usize,
        covered_lines: covered as usize,
        coverage_percent: coverage_percent.map(round2),
        crap,
        risk_level: crap
            .map_or(
                "unknown",
                |value| if value > 30.0 { "high" } else { "normal" },
            )
            .into(),
    }
}

fn crap_score(complexity: usize, coverage_percent: f64) -> f64 {
    let complexity = complexity as f64;
    let uncovered = 1.0 - (coverage_percent / 100.0).clamp(0.0, 1.0);
    round2(complexity.powi(2) * uncovered.powi(3) + complexity)
}

#[cfg(test)]
mod tests {
    use crate::measurement::{InputSnapshot, Produced, Publication, Rows, publish_in};
    use crate::schema::{CoverageLine, FunctionRisk};
    use crate::store::Store;

    /// A function's coverage is that of its own lines: a helper declared in
    /// its body and never called leaves it fully covered.
    #[test]
    fn crap_uses_the_current_runs_coverage_of_each_functions_own_lines() -> anyhow::Result<()> {
        let (_root, config) = crate::test_support::source_project(Some(
            "pub fn value(flag: bool) -> u8 {\n    fn unused(flag: bool) -> u8 {\n        if flag { 2 } else { 3 }\n    }\n    if flag { 1 } else { 0 }\n}\n",
        ))?;
        let context =
            crate::facts::RunContext::new(&config, &[crate::tool::MeasureTool::FunctionRisk])?;
        let snapshot = InputSnapshot::capture(&config);
        let store = Store::open(&config.output_dir)?;
        let rows = store.scratch(|evidence| {
            let risk = |evidence| match super::produce(&config.project_root, &context, evidence)? {
                Produced::Rows(output) => Ok(output),
                Produced::Document(_) => anyhow::bail!("function risk is typed"),
            };
            let without = risk(evidence)?;
            assert_eq!(
                without.confidence.as_ref().map(|c| c["complete"].clone()),
                Some(false.into())
            );
            // Lines 2 to 4, the nested helper, are never run.
            let coverage = coverage_rows(1..=6, 2..=4);
            let confidence = serde_json::json!({"complete": true, "partial": false, "observed_inputs": {"line_model": crate::schema::LINE_MODEL}});
            publish_in(
                evidence,
                &config,
                &snapshot,
                &Publication::rows("coverage".into(), confidence, coverage),
            )?;
            Ok(risk(evidence)?.rows.json())
        })?;
        let functions: Vec<FunctionRisk> = serde_json::from_value(rows["function_risk"].clone())?;
        let (value, unused) = (
            row(&functions, "lib::value")?,
            row(&functions, "lib::unused")?,
        );
        assert_eq!((value.executable_lines, value.covered_lines), (3, 3));
        assert_eq!((unused.executable_lines, unused.covered_lines), (3, 0));
        assert_eq!(value.coverage_percent, Some(100.0));
        assert_eq!(value.crap, Some(value.cyclomatic_complexity as f64));
        Ok(())
    }

    /// Coverage of `lines` of `src/lib.rs`, all covered except `uncovered`.
    fn coverage_rows(
        lines: std::ops::RangeInclusive<u64>,
        uncovered: std::ops::RangeInclusive<u64>,
    ) -> Rows {
        let mut rows = Rows::default();
        rows.add(
            lines
                .map(|line| CoverageLine {
                    path: "src/lib.rs".into(),
                    line,
                    covered: !uncovered.contains(&line),
                })
                .collect(),
        );
        rows
    }

    fn row<'a>(functions: &'a [FunctionRisk], name: &str) -> anyhow::Result<&'a FunctionRisk> {
        functions
            .iter()
            .find(|function| function.qualified_name == name)
            .ok_or_else(|| anyhow::anyhow!("no function_risk row for {name}"))
    }
}
