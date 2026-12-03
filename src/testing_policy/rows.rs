//! The test-quality document as typed rows: per-test signals and the
//! testing-policy review (behaviors, observations, candidates, experiments).
use crate::measurement::Rows;
use crate::measurement::field::{each, lines, optional, text};
use crate::schema::{
    BehaviorObservation, BehaviorReview, ContextualEvidence, FaultExperiment, TestQuality,
    TestingCandidate, TestingPolicyReview,
};
use serde_json::Value;

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    let tests = each(&data["tests"])
        .filter_map(|test| serde_json::from_value::<TestQuality>(test.clone()).ok());
    rows.add(tests.collect::<Vec<_>>());
    let policy = &data["testing_policy"];
    if policy.is_null() {
        return;
    }
    let sensitivity = &policy["sensitivity"];
    let behaviors = each(&policy["behaviors"]).collect::<Vec<_>>();
    rows.add(vec![review(policy)])
        .add(
            behaviors
                .iter()
                .map(|row| behavior(row))
                .collect::<Vec<_>>(),
        )
        .add(
            behaviors
                .iter()
                .flat_map(|row| observations(row))
                .collect::<Vec<_>>(),
        )
        .add(
            each(&policy["candidates"])
                .map(candidate)
                .collect::<Vec<_>>(),
        )
        .add(
            each(&sensitivity["records"])
                .map(experiment)
                .collect::<Vec<_>>(),
        )
        .add(
            each(&policy["contextual_evidence"])
                .map(contextual)
                .collect::<Vec<_>>(),
        );
}

fn review(policy: &Value) -> TestingPolicyReview {
    let sensitivity = &policy["sensitivity"];
    TestingPolicyReview {
        status: text(&policy["status"]),
        manifest: policy["manifest"].as_str().map(Into::into),
        execution_evidence: text(&policy["execution_evidence"]),
        sensitivity_status: text(&sensitivity["status"]),
        subject_fingerprint: optional(&sensitivity["subject_fingerprint"]),
        limitations: lines(&policy["limitations"]),
    }
}

fn behavior(row: &Value) -> BehaviorReview {
    let declared = &row["declared"];
    BehaviorReview {
        behavior_id: text(&declared["id"]),
        description: text(&declared["description"]),
        requirement: text(&declared["requirement"]),
        scope: text(&declared["scope"]),
        required: declared["required"] == true,
        owner_role: text(&declared["owner"]["role"]),
        owner_test_count: declared["owner"]["tests"].as_array().map_or(0, Vec::len),
        risks: lines(&declared["risks"]),
        reviewer: text(&declared["reviewer"]),
        status: text(&row["status"]),
    }
}

fn observations(row: &Value) -> impl Iterator<Item = BehaviorObservation> + '_ {
    let behavior = text(&row["declared"]["id"]);
    each(&row["observed"]).map(move |observed| {
        let test = &observed["test"];
        BehaviorObservation {
            behavior_id: behavior.clone(),
            package: text(&test["package"]),
            target: text(&test["target"]),
            path: text(&test["path"]),
            name: text(&test["name"]),
            resolution: text(&observed["resolution"]),
            execution: text(&observed["execution"]),
        }
    })
}

fn candidate(row: &Value) -> TestingCandidate {
    TestingCandidate {
        candidate_id: text(&row["candidate_id"]),
        behavior_id: text(&row["declared"]["behavior"]),
        candidate_status: text(&row["candidate_status"]),
        replacement_owner: optional(&row["replacement_owner"]),
        estimated_registrations_per_hour: row["estimated_registrations_per_hour"].as_f64(),
    }
}

fn experiment(record: &Value) -> FaultExperiment {
    FaultExperiment {
        experiment_id: text(&record["observation"]["id"]),
        behavior_id: text(&record["observation"]["behavior"]),
        status: text(&record["status"]),
    }
}

fn contextual(row: &Value) -> ContextualEvidence {
    ContextualEvidence {
        artifact: text(&row["artifact"]),
        status: text(&row["status"]),
        limitation: text(&row["limitation"]),
    }
}
