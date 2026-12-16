//! Declared risk ownership is separate from observed execution and inferred value.
mod disposition;
mod model;
mod ownership;
mod requirements;
mod schema;
mod sensitivity;

pub(crate) use requirements::{
    RULE as REQUIRED_OWNER_RULE, unavailability as required_owner_unavailability,
};

use anyhow::{Context, Result};
pub(crate) use model::Config;
pub(crate) use schema::config_schema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;

use crate::{config::LensConfig, measurement::MeasurementConfidence};
use model::{Behavior, Manifest, TestSelector};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    test: TestSelector,
    resolution: String,
    execution: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BehaviorReview {
    declared: Behavior,
    observed: Vec<Observation>,
    status: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    version: u32,
    status: String,
    manifest: Option<String>,
    execution_evidence: String,
    #[serde(default)]
    execution_context: Value,
    behaviors: Vec<BehaviorReview>,
    #[serde(default)]
    candidates: Vec<Value>,
    #[serde(default)]
    contextual_evidence: Vec<Value>,
    #[serde(default)]
    sensitivity: Value,
    limitations: Vec<String>,
}

pub(crate) fn review(
    config: &LensConfig,
    fingerprint: &Value,
    evidence: &crate::store::Transaction<'_>,
    tests: &[Value],
    confidence: &mut MeasurementConfidence,
    findings: &mut Vec<Value>,
) -> Result<Value> {
    let mut review = Review::not_configured();
    if let Some(settings) = &config.testing_policy {
        review.manifest = Some(settings.manifest.clone());
        match load(config, settings) {
            Ok(manifest) => {
                let execution = ownership::Execution::load(evidence, fingerprint);
                review.execution_evidence = execution.status.clone();
                review.execution_context = execution_context(config);
                review.status = "reviewed".into();
                for behavior in manifest.behaviors {
                    review.behaviors.push(ownership::review_behavior(
                        behavior,
                        tests,
                        &execution,
                        &settings.manifest,
                        findings,
                    ));
                }
                review.candidates = disposition::candidates(
                    &config.project_root,
                    settings,
                    manifest.dispositions,
                    &review.behaviors,
                    tests,
                    findings,
                );
                review.contextual_evidence = contextual_evidence(fingerprint, evidence);
                review.sensitivity = sensitivity::review(config, &review.behaviors, confidence);
                findings.extend(sensitivity::advice(
                    &settings.manifest,
                    &review.behaviors,
                    &review.sensitivity,
                ));
                findings.extend(requirements::findings(
                    &settings.manifest,
                    &review.behaviors,
                ));
            }
            Err(error) => {
                review.status = "unavailable".into();
                let reason = format!("testing policy manifest: {error:#}");
                confidence.mark_partial(&reason);
                review.limitations.push(reason);
            }
        }
    }
    Ok(serde_json::to_value(review)?)
}

impl Review {
    /// A review of no manifest, with the limits every review states.
    fn not_configured() -> Self {
        Self {
            version: 1,
            status: "not_configured".into(),
            manifest: None,
            execution_evidence: "not_requested".into(),
            execution_context: Value::Null,
            behaviors: Vec::new(),
            candidates: Vec::new(),
            contextual_evidence: Vec::new(),
            sensitivity: json!({"status": "not_configured", "records": [], "subject_fingerprint": null}),
            limitations: vec![
                "Declarations are reviewed claims, not proof of behavior or boundary coverage.".into(),
                "Aggregate coverage and syntax cannot establish test-specific protection or redundancy.".into(),
                "Only exact discovered Rust tests are supported; external harnesses remain unresolved.".into(),
            ],
        }
    }
}

/// The configured test command and scope that owner executions are judged in.
fn execution_context(config: &LensConfig) -> Value {
    json!({
        "artifact": "correctness-run",
        "configured_command": std::iter::once("cargo".to_string())
            .chain(config.verification.cargo_test_arguments()).collect::<Vec<_>>(),
        "verification_scope": config.verification,
        "limitation": "Configured context, not certification of every environment named in the manifest. Execution availability is reported separately.",
    })
}

fn load(config: &LensConfig, settings: &Config) -> Result<Manifest> {
    let path = config.project_root.join(&settings.manifest);
    let manifest: Manifest = toml::from_str(
        &fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?,
    )?;
    manifest.validate()?;
    Ok(manifest)
}

pub(super) fn finding(manifest: &str, behavior: &Behavior, rule: &str, message: &str) -> Value {
    json!({
        "rule_id": rule, "category": "heuristic", "kind": "testing-policy",
        "severity": "advisory", "path": manifest, "line": 1,
        "source": "rqlens_testing_policy", "behavior_id": behavior.id,
        "message": format!("{}: {message}", behavior.id),
        "review_required": true, "evidence_basis": "declared_ownership_and_bounded_observations",
        "risks": behavior.risks, "requirement": behavior.requirement,
    })
}

fn contextual_evidence(
    fingerprint: &Value,
    evidence: &crate::store::Transaction<'_>,
) -> Vec<Value> {
    [
        (
            "clones",
            "Text/AST similarity is not equivalent behavioral protection.",
        ),
        (
            "coverage",
            "Aggregate execution reach does not identify owners or assertion sensitivity.",
        ),
        (
            "practices-slow",
            "rust.tests.mutation metrics are bounded aggregate observations, not owner-specific sensitivity.",
        ),
    ]
    .into_iter()
    .map(|(tool, limitation)| {
        use crate::evidence::InputStatus;
        let digest = fingerprint["digest"].as_str().unwrap_or_default();
        let status = match crate::evidence::state_in(evidence, tool, digest).status {
            InputStatus::Available => "current",
            InputStatus::Stale => "stale",
            InputStatus::Missing => "unavailable",
            InputStatus::Partial => "partial",
        };
        json!({"artifact": tool, "status": status, "limitation": limitation})
    })
    .collect()
}
