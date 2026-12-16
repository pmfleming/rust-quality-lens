use serde_json::Value;

use super::{
    BehaviorReview, Observation, finding,
    model::{Behavior, TestSelector},
};
use crate::evidence::InputStatus;
use crate::schema::{TestCase, TestRun};
use crate::store::Transaction;

pub(super) struct Execution {
    pub(super) status: String,
    tests: Vec<TestCase>,
}

impl Execution {
    /// Executed test statuses from the run's `correctness-run` evidence.
    pub(super) fn load(evidence: &Transaction<'_>, fingerprint: &Value) -> Self {
        let digest = fingerprint["digest"].as_str().unwrap_or_default();
        let state = crate::evidence::state_in(evidence, "correctness-run", digest);
        match state.status {
            InputStatus::Available => Self {
                status: evidence
                    .rows::<TestRun>("correctness-run")
                    .ok()
                    .and_then(|mut rows| rows.pop())
                    .and_then(|run| run.run_status)
                    .unwrap_or_else(|| "not_run".into()),
                tests: evidence
                    .rows::<TestCase>("correctness-run")
                    .unwrap_or_default(),
            },
            InputStatus::Stale => Self {
                status: "stale".into(),
                tests: vec![],
            },
            InputStatus::Missing => Self {
                status: "unavailable".into(),
                tests: vec![],
            },
            _ => Self {
                status: "partial".into(),
                tests: vec![],
            },
        }
    }

    fn status_for(&self, selector: &TestSelector) -> String {
        // The legacy runner may fall back to a qualified name. Do not promote
        // duplicate names across packages/targets into owner-specific evidence.
        let names = self
            .tests
            .iter()
            .filter(|test| test.qualified_name == selector.name)
            .count();
        if names != 1 {
            return "unknown".into();
        }
        self.tests
            .iter()
            .find(|test| {
                test.defining_package == selector.package
                    && test.defining_target == selector.target
                    && test.path == selector.path
                    && test.qualified_name == selector.name
            })
            .map_or_else(|| "unknown".into(), |test| test.last_status.clone())
    }

    /// How `selector` resolves among `tests`, and its execution if it does.
    fn observe(&self, selector: &TestSelector, tests: &[Value]) -> Observation {
        let resolution = resolve(selector, tests);
        Observation {
            test: selector.clone(),
            resolution: resolution.into(),
            execution: if resolution == "resolved" {
                self.status_for(selector)
            } else {
                "unknown".into()
            },
        }
    }
}

pub(super) fn review_behavior(
    behavior: Behavior,
    tests: &[Value],
    execution: &Execution,
    path: &str,
    findings: &mut Vec<Value>,
) -> BehaviorReview {
    let observed = behavior
        .owner
        .tests
        .iter()
        .map(|selector| execution.observe(selector, tests))
        .collect::<Vec<_>>();
    let status = owner_status(&observed, &execution.status);
    if status != "observed_pass" {
        let advice = owner_advice(status, &execution.status);
        findings.push(finding(
            path,
            &behavior,
            "rust.testing.owner-review",
            advice,
        ));
    }
    if !behavior.substituted_boundaries.is_empty() {
        findings.push(finding(path, &behavior, "rust.testing.boundary-review",
            "Limit the claim to real exercised implementations; doubles do not establish coverage of replaced boundaries."));
    }
    for support in &behavior.supporting {
        if support.distinct_risk.trim().is_empty() {
            let mut row = finding(
                path,
                &behavior,
                "rust.testing.overlap-review",
                "Review this supporting test for a distinct important risk before retaining or removing it.",
            );
            row["candidate"] = serde_json::json!(support.test);
            findings.push(row);
        }
    }
    BehaviorReview {
        declared: behavior,
        observed,
        status: status.into(),
    }
}

/// What to do about an owner that was not observed to pass.
fn owner_advice(status: &str, run: &str) -> &'static str {
    match status {
        "unresolved" => {
            "Resolve a primary owner at the highest practical level; missing discovery is not proof that no protection exists."
        }
        "observed_failure" => "Repair the retained owner; do not add duplicate tests by default.",
        _ if run == "partial" => {
            "Inspect the correctness-run evidence gaps before rerunning tests; a passing suite can still have incomplete inventory or attribution. This is not an observed owner failure."
        }
        _ => {
            "Run the retained owner in its required scope; execution is unknown, skipped, stale or incomplete."
        }
    }
}

pub(super) fn resolve(selector: &TestSelector, tests: &[Value]) -> &'static str {
    match tests
        .iter()
        .filter(|test| {
            test["package_name"] == selector.package
                && test["target_name"] == selector.target
                && test["relative_path"] == selector.path
                && test["qualified_name"] == selector.name
        })
        .count()
    {
        0 => "unresolved",
        1 => "resolved",
        _ => "ambiguous",
    }
}

pub(super) fn owner_status(observed: &[Observation], run: &str) -> &'static str {
    if observed.is_empty() || observed.iter().any(|row| row.resolution != "resolved") {
        "unresolved"
    } else if observed.iter().any(|row| row.execution == "failed") {
        "observed_failure"
    } else if run == "passed" && observed.iter().all(|row| row.execution == "passed") {
        "observed_pass"
    } else {
        "unknown"
    }
}
