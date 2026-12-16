use std::collections::BTreeMap;

use crate::risk_model::CorrectnessFacts;
use crate::schema::{TestCase, TestRun};
use crate::store::Transaction;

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
    /// Test outcomes per module from `tool`'s test cases and test run.
    pub(super) fn load(evidence: &Transaction<'_>, tool: &str) -> Self {
        let run = evidence.rows::<TestRun>(tool).unwrap_or_default();
        let run = run.first();
        let mut by_module = BTreeMap::<String, CorrectnessFacts>::new();
        for test in evidence.rows::<TestCase>(tool).unwrap_or_default() {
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

#[cfg(test)]
mod tests {
    use super::{coverage_index, update_correctness};
    use crate::risk_model::CorrectnessFacts;
    use crate::schema::CoverageMetric;

    #[test]
    fn test_statuses_are_counted_by_outcome() {
        let mut facts = CorrectnessFacts::default();
        for status in ["passed", "failed", "skipped", "ignored", "timed-out"] {
            update_correctness(&mut facts, status);
        }
        let counts = (facts.failed_count, facts.skipped_count, facts.unknown_count);
        assert_eq!((facts.test_count, counts), (5, (1, 2, 1)));
    }

    /// Modules are indexed by identity where coverage names one, else by key;
    /// a file without a percentage is not a zero.
    #[test]
    fn file_coverage_is_indexed_by_module_identity_or_key() {
        let file = |module_id: Option<&str>, module_key: &str, percent| CoverageMetric {
            path: None,
            module_key: Some(module_key.into()),
            module_id: module_id.map(str::to_string),
            package_name: None,
            target_name: None,
            metric: "lines".into(),
            count: 4,
            covered: 2,
            percent,
            available: true,
        };
        let index = coverage_index(&[
            file(Some("p::t::a"), "a", Some(50.0)),
            file(None, "b", Some(25.0)),
            file(None, "c", None),
        ]);
        let expected = [("b".to_string(), 25.0), ("p::t::a".to_string(), 50.0)];
        assert_eq!(index, expected.into());
    }
}
