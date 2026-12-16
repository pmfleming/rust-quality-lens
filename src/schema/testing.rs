//! Test-quality and testing-policy review tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Syntax-observed quality signals of one test.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestQuality {
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) path: String,
    pub(crate) relative_path: String,
    pub(crate) line: u64,
    pub(crate) module_key: String,
    pub(crate) module_id: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    /// Checks in the test's own body, closures included: macros whose name
    /// contains `assert` or `snapshot`, `ensure!`, `ensure_eq!` and
    /// `ensure_ne!`, and calls of functions named `assert_*`. Those inside a
    /// function or other item declared in the body are not the test's.
    pub(crate) assertion_count: u64,
    /// Calls by path in the test's own body that resolve, by name, to a
    /// function of the project's test code that checks, directly or through
    /// further calls resolved the same way: a function declared in the body,
    /// then one in the same file, then one in the files of the same target.
    /// A method call, or a name several functions share, resolves to none.
    /// `rust.test.no-assertion` reports a test for which this and
    /// `assertion_count` are both zero.
    pub(crate) checking_helper_call_count: u64,
    /// Calls in the test's own body, counted like `assertion_count`.
    pub(crate) sut_call_count: u64,
    pub(crate) ignored: bool,
}

impl Table for TestQuality {
    const NAME: &'static str = "test_quality";
}

/// The testing-policy review as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestingPolicyReview {
    /// `not_configured`, `reviewed` or `unavailable`.
    pub(crate) status: String,
    pub(crate) manifest: Option<String>,
    pub(crate) execution_evidence: String,
    pub(crate) sensitivity_status: String,
    pub(crate) subject_fingerprint: Option<String>,
    pub(crate) limitations: String,
}

impl Table for TestingPolicyReview {
    const NAME: &'static str = "testing_policy_review";
}

/// One declared behavior and its review outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BehaviorReview {
    pub(crate) behavior_id: String,
    pub(crate) description: String,
    pub(crate) requirement: String,
    pub(crate) scope: String,
    pub(crate) required: bool,
    pub(crate) owner_role: String,
    pub(crate) owner_test_count: usize,
    pub(crate) risks: String,
    pub(crate) reviewer: String,
    /// `observed_pass`, `observed_failure`, `partial`, `unknown` or `unresolved`.
    pub(crate) status: String,
}

impl Table for BehaviorReview {
    const NAME: &'static str = "behavior_review";
}

/// How one owner test of a behavior resolved and executed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BehaviorObservation {
    pub(crate) behavior_id: String,
    pub(crate) package: String,
    pub(crate) target: String,
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) resolution: String,
    pub(crate) execution: String,
}

impl Table for BehaviorObservation {
    const NAME: &'static str = "behavior_observation";
}

/// A declared consolidation or retirement candidate and its review state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestingCandidate {
    pub(crate) candidate_id: String,
    pub(crate) behavior_id: String,
    pub(crate) candidate_status: String,
    pub(crate) replacement_owner: Option<String>,
    pub(crate) estimated_registrations_per_hour: Option<f64>,
}

impl Table for TestingCandidate {
    const NAME: &'static str = "testing_candidate";
}

/// One imported fault-sensitivity experiment and its classification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FaultExperiment {
    pub(crate) experiment_id: String,
    pub(crate) behavior_id: String,
    pub(crate) status: String,
}

impl Table for FaultExperiment {
    const NAME: &'static str = "fault_experiment";
}

/// Whether contextual evidence a review cites is current.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContextualEvidence {
    pub(crate) artifact: String,
    pub(crate) status: String,
    pub(crate) limitation: String,
}

impl Table for ContextualEvidence {
    const NAME: &'static str = "contextual_evidence";
}
