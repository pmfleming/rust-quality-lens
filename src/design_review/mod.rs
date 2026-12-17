//! Declared human judgments are not syntax/compiled facts, authenticated identities or proofs.
mod binding;
mod evaluate;
mod model;
mod schema;
use crate::{config::LensConfig, util::stable_hash};
use anyhow::{Context, Result};
use clap::ValueEnum;
pub(crate) use model::Config;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
const REGISTRY: &str = include_str!("../../contracts/design-review-topics.json");
pub(crate) const RULE: &str = "rust.design.required-review";
pub(crate) const UNIT: &str = "unmet-required-human-review-obligation";
#[derive(Clone, Debug, ValueEnum)]
pub(crate) enum Action {
    Schema,
    Rubric,
    Fingerprint,
    Prepare,
    Inspect,
}
pub(crate) fn rubric() -> Value {
    serde_json::from_str(REGISTRY).unwrap_or(Value::Null)
}
pub(super) fn rubric_digest() -> String {
    stable_hash(REGISTRY)
}
pub(super) fn requirement_digest(requirement: &model::Requirement) -> String {
    stable_hash(&json!({"requirement":requirement,"rubric_digest":rubric_digest()}).to_string())
}
pub(crate) fn config_schema() -> Value {
    schema::config()
}
/// What [`evaluate()`] decides: evidence, findings, and why it could not, if so.
pub(crate) struct Projection {
    pub evidence: Value,
    pub findings: Vec<Value>,
    pub unavailable: Option<String>,
}
pub(crate) fn evaluate(config: &LensConfig) -> Projection {
    let mut projection = evaluate::evaluate(
        &config.project_root,
        config.design_review.as_ref(),
        crate::clock::now(),
    );
    crate::findings::policy_context(&config.policy, &mut projection.findings);
    if projection
        .findings
        .iter()
        .any(|finding| finding["policy_scope"]["included"] == false)
    {
        projection.unavailable = Some("required review obligations cannot be excluded into accepted coverage; revise the declared requirements explicitly".into());
        projection.evidence["required_coverage_complete"] = json!(false);
        projection.evidence["status"] = json!("incomplete");
        projection.evidence["accepted_required"] = Value::Null;
        projection.evidence["unmet_required"] = Value::Null;
        projection.evidence["required_human_declarations_satisfied"] = Value::Null;
    }
    projection
}
/// Stable source/manifest freshness only: wall-clock validity is separately rechecked live.
pub(crate) fn freshness(root: &Path, config: &Config) -> Value {
    let manifest = match binding::manifest_bytes(root, config) {
        Ok(bytes) => {
            json!({"digest":stable_hash(&bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>()),"path":config.manifest})
        }
        Err(error) => json!({"path":config.manifest,"unavailable":error.to_string()}),
    };
    let sources = config.requirements.iter().map(|requirement| {
        let snapshot = binding::snapshot(root,config,requirement);
        json!({"requirement_digest":requirement_digest(requirement),"binding":snapshot.as_ref().ok(),"error":snapshot.err().map(|error| error.to_string())})
    }).collect::<Vec<_>>();
    json!({"rubric_digest":rubric_digest(),"manifest":manifest,"sources":sources})
}
pub(crate) fn inspect(action: Action, config: Option<PathBuf>) -> Result<Value> {
    match action {
        Action::Schema => return Ok(schema::manifest()),
        Action::Rubric => return Ok(rubric()),
        _ => {}
    }
    let (root, settings) = crate::config::design_review_configuration(config)?;
    match action {
        Action::Inspect => {
            let projection = evaluate::evaluate(&root, settings.as_ref(), crate::clock::now());
            Ok(
                json!({"evidence":projection.evidence,"findings":projection.findings,"unavailable":projection.unavailable}),
            )
        }
        Action::Fingerprint => Ok(freshness(
            &root,
            settings
                .as_ref()
                .context("design_review is not configured")?,
        )),
        Action::Prepare => prepare(
            &root,
            settings
                .as_ref()
                .context("design_review is not configured")?,
        ),
        _ => unreachable!("schema/rubric handled without configuration"),
    }
}
fn prepare(root: &Path, config: &Config) -> Result<Value> {
    evaluate::validate_requirements(config)?;
    let records = config.requirements.iter().map(|requirement| -> Result<model::Record> {
        Ok(model::Record { requirement_id:requirement.id.clone(),topic:requirement.topic.clone(),requirement_digest:requirement_digest(requirement),binding:binding::snapshot(root,config,requirement)?,
            decision:model::Decision::PendingHuman,reviewer:model::Reviewer { kind:model::ReviewerKind::Ai,identity:"Automated AI draft preparation; no human review performed".into() },
            rationale:format!("Pending human review of {}: the source snapshot was prepared automatically. No acceptance, applicability, design adequacy or safety judgment has been made. A human reviewer must address the topic's rubric against this exact scope.",requirement.id),drafted_at:Some(crate::clock::now_rfc3339()),reviewed_at:None,expires_at:None,observations:Vec::new() })
    }).collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_value(model::Manifest {
        schema_version: 1,
        rubric_digest: rubric_digest(),
        records,
    })?)
}
