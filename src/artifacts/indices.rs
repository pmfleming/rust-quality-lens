use serde_json::Value;
use std::collections::BTreeMap;

use crate::artifacts::{artifact_payload, first_f64, module_from_record};
use crate::risk_model::CorrectnessFacts;

pub(super) fn hotspot_index(rows: &[crate::schema::ModuleHotspot]) -> BTreeMap<String, f64> {
    rows.iter()
        .filter_map(|row| Some((row, row.score?)))
        .flat_map(|(row, score)| {
            [
                (row.module_id.clone(), score),
                (row.module_key.clone(), score),
            ]
        })
        .collect()
}

pub(super) fn metric_index(value: &Value, score_keys: &[&str]) -> BTreeMap<String, f64> {
    artifact_payload(value)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let module = module_from_record(row)?;
            let score = first_f64(row, score_keys)?;
            Some((module, score))
        })
        .collect()
}

pub(super) fn coverage_index(files: &[crate::schema::CoverageMetric]) -> BTreeMap<String, f64> {
    files
        .iter()
        .filter_map(|file| {
            Some((
                file.module_id.clone().or_else(|| file.module_key.clone())?,
                file.percent?,
            ))
        })
        .collect()
}

#[derive(Clone, Default)]
pub(crate) struct CorrectnessIndex {
    by_module: BTreeMap<String, CorrectnessFacts>,
    run_failed: bool,
    compile_failed: bool,
}

impl CorrectnessIndex {
    pub(super) fn from_rows(
        tests: &[crate::schema::TestCase],
        run: Option<&crate::schema::TestRun>,
    ) -> Self {
        let mut by_module = BTreeMap::<String, CorrectnessFacts>::new();
        for test in tests {
            let ids = test.module_list("tested_module_ids");
            let modules = if !ids.is_empty() {
                ids
            } else if !test.module_list("tested_modules").is_empty() {
                test.module_list("tested_modules")
            } else {
                vec![test.module.as_str()]
            };
            for module in modules {
                update_correctness(
                    by_module.entry(module.to_string()).or_default(),
                    &test.last_status,
                );
            }
        }
        Self {
            by_module,
            run_failed: run.is_some_and(|run| run.run_failed),
            compile_failed: run.is_some_and(|run| run.compile_failed),
        }
    }

    pub(crate) fn for_module(&self, module: &str) -> CorrectnessFacts {
        let mut facts = self.by_module.get(module).cloned().unwrap_or_default();
        facts.run_failed = self.run_failed;
        facts.compile_failed = self.compile_failed;
        facts
    }

    pub(crate) fn for_module_identity(
        &self,
        module_id: &str,
        module_key: &str,
    ) -> CorrectnessFacts {
        let selected = if self.by_module.contains_key(module_id) {
            module_id
        } else {
            module_key
        };
        self.for_module(selected)
    }
}

fn update_correctness(facts: &mut CorrectnessFacts, status: &str) {
    facts.test_count += 1;
    match status {
        "failed" => facts.failed_count += 1,
        "skipped" | "ignored" => facts.skipped_count += 1,
        "passed" => {}
        _ => facts.unknown_count += 1,
    }
}
