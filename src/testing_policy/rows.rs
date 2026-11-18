//! The test-quality document as typed rows: per-test signals and the
//! testing-policy review (behaviors, observations, candidates, experiments).
use crate::measurement::Rows;
use crate::schema::{
    BehaviorObservation, BehaviorReview, ContextualEvidence, FaultExperiment, TestQuality,
    TestingCandidate, TestingPolicyReview,
};
use serde_json::Value;

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    rows.add(
        data["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|test| serde_json::from_value::<TestQuality>(test.clone()).ok())
            .collect::<Vec<_>>(),
    );
    let policy = &data["testing_policy"];
    if policy.is_null() {
        return;
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let json = |value: &Value| (!value.is_null()).then(|| value.to_string());
    let list = |value: &Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let sensitivity = &policy["sensitivity"];
    rows.add(vec![TestingPolicyReview {
        status: text(&policy["status"]),
        manifest: policy["manifest"].as_str().map(Into::into),
        execution_evidence: text(&policy["execution_evidence"]),
        sensitivity_status: text(&sensitivity["status"]),
        subject_fingerprint: json(&sensitivity["subject_fingerprint"]),
        limitations: list(&policy["limitations"]),
    }]);
    let behaviors = items(&policy["behaviors"]);
    rows.add(
        behaviors
            .iter()
            .map(|row| {
                let declared = &row["declared"];
                BehaviorReview {
                    behavior_id: text(&declared["id"]),
                    description: text(&declared["description"]),
                    requirement: text(&declared["requirement"]),
                    scope: text(&declared["scope"]),
                    required: declared["required"] == true,
                    owner_role: text(&declared["owner"]["role"]),
                    owner_test_count: declared["owner"]["tests"].as_array().map_or(0, Vec::len),
                    risks: list(&declared["risks"]),
                    reviewer: text(&declared["reviewer"]),
                    status: text(&row["status"]),
                }
            })
            .collect::<Vec<_>>(),
    )
    .add(
        behaviors
            .iter()
            .flat_map(|row| {
                let behavior = text(&row["declared"]["id"]);
                items(&row["observed"])
                    .into_iter()
                    .map(move |observed| BehaviorObservation {
                        behavior_id: behavior.clone(),
                        package: text(&observed["test"]["package"]),
                        target: text(&observed["test"]["target"]),
                        path: text(&observed["test"]["path"]),
                        name: text(&observed["test"]["name"]),
                        resolution: text(&observed["resolution"]),
                        execution: text(&observed["execution"]),
                    })
            })
            .collect::<Vec<_>>(),
    )
    .add(
        items(&policy["candidates"])
            .iter()
            .map(|row| TestingCandidate {
                candidate_id: text(&row["candidate_id"]),
                behavior_id: text(&row["declared"]["behavior"]),
                candidate_status: text(&row["candidate_status"]),
                replacement_owner: json(&row["replacement_owner"]),
                estimated_registrations_per_hour: row["estimated_registrations_per_hour"].as_f64(),
            })
            .collect::<Vec<_>>(),
    )
    .add(
        items(&sensitivity["records"])
            .iter()
            .map(|record| FaultExperiment {
                experiment_id: text(&record["observation"]["id"]),
                behavior_id: text(&record["observation"]["behavior"]),
                status: text(&record["status"]),
            })
            .collect::<Vec<_>>(),
    )
    .add(
        items(&policy["contextual_evidence"])
            .iter()
            .map(|row| ContextualEvidence {
                artifact: text(&row["artifact"]),
                status: text(&row["status"]),
                limitation: text(&row["limitation"]),
            })
            .collect::<Vec<_>>(),
    );
}
