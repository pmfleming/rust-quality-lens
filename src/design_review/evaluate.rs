use super::{
    RULE, UNIT, binding,
    model::{Binding, Config, Decision, Manifest, Record, Requirement, ReviewerKind},
    requirement_digest, rubric, rubric_digest,
};
use crate::clock::{Duration, OffsetDateTime};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub(crate) struct Projection {
    pub evidence: Value,
    pub findings: Vec<Value>,
    pub unavailable: Option<String>,
}
struct State {
    name: &'static str,
    qualified: bool,
    unsupported: bool,
}
impl State {
    fn unmet(name: &'static str) -> Self {
        Self {
            name,
            qualified: false,
            unsupported: false,
        }
    }
    fn unsupported(name: &'static str) -> Self {
        Self {
            name,
            qualified: false,
            unsupported: true,
        }
    }
}
pub(super) fn evaluate(root: &Path, config: Option<&Config>, now: OffsetDateTime) -> Projection {
    let Some(config) = config else {
        return Projection {
            evidence: json!({"status":"disabled","accepted_required":null,"identity_authenticated":false}),
            findings: Vec::new(),
            unavailable: Some("human design review is not configured".into()),
        };
    };
    let mut errors = Vec::new();
    let manifest = read_manifest(root, config, &mut errors);
    if let Err(error) = validate_requirements(config) {
        errors.push(error.to_string());
    }
    let obligations =
        Obligations::evaluate(root, config, manifest.as_ref(), now, errors.is_empty());
    let required = config
        .requirements
        .iter()
        .filter(|requirement| requirement.required)
        .count();
    if required == 0 {
        errors.push("no nonempty required review scope is declared".into());
    }
    let complete = errors.is_empty() && obligations.supported;
    let unavailable = (!complete).then(|| {
        format!(
            "required human review coverage unsupported/incomplete: {}",
            errors
                .first()
                .map(String::as_str)
                .unwrap_or("one or more required source/binding scopes are unsupported")
        )
    });
    let unmet = obligations.findings.len();
    let evidence = json!({"schema_version":1,"rubric_version":"design-review-v1","rubric_digest":rubric_digest(),"evaluated_at":crate::clock::rfc3339(now),
        "status":if complete {"evaluated"} else {"incomplete"},"counting_unit":UNIT,"required_obligations":required,"unmet_required":complete.then_some(unmet),"observed_unmet_required":unmet,"accepted_required":complete.then_some(required.saturating_sub(unmet)),
        "required_coverage_complete":complete,"required_human_declarations_satisfied":complete.then_some(unmet == 0),"coverage_meaning":"machine evaluation of declared obligations, not completed or authenticated human design review","errors":errors,"obligations":obligations.rows,"identity_authenticated":false,
        "limitations":LIMITATIONS});
    Projection {
        evidence,
        findings: obligations.findings,
        unavailable,
    }
}

const LIMITATIONS: [&str; 5] = [
    "Human kind/identity and judgments are declarations, not authenticated approvals or safety/API proofs",
    "Rationale length checks establish minimum record shape, not usefulness or correctness",
    "Applicability is configured per topic/source; syntax and compiled observations never substitute for human judgment",
    "No sandbox against concurrently malicious filesystem replacement; scope must remain stable during inspection",
    "A configured numeric debt budget is not acceptance of the outstanding review records",
];

/// Each requirement's state, and a finding for every required one not met.
struct Obligations {
    rows: Vec<Value>,
    findings: Vec<Value>,
    /// Every required requirement's scope could be evaluated.
    supported: bool,
}

impl Obligations {
    fn evaluate(
        root: &Path,
        config: &Config,
        manifest: Option<&Manifest>,
        now: OffsetDateTime,
        manifest_valid: bool,
    ) -> Self {
        let records = manifest
            .map(|manifest| {
                manifest
                    .records
                    .iter()
                    .map(|record| (record.requirement_id.as_str(), record))
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let mut obligations = Self {
            rows: Vec::new(),
            findings: Vec::new(),
            supported: true,
        };
        for requirement in &config.requirements {
            let record = records.get(requirement.id.as_str()).copied();
            let snapshot = binding::snapshot(root, config, requirement);
            let state = obligation_state(
                requirement,
                record,
                snapshot.as_ref().ok(),
                manifest,
                now,
                manifest_valid,
            );
            obligations.supported &= !(requirement.required && state.unsupported);
            let binding_error = snapshot.as_ref().err().map(ToString::to_string);
            let row = json!({"requirement":requirement,"requirement_digest":requirement_digest(requirement),"state":state.name,"qualified_human_declaration":state.qualified,
                "binding":snapshot.ok(),"binding_error":binding_error,"record":record,"guidance":rubric()["topics"][&requirement.topic]});
            if requirement.required && !state.qualified {
                obligations.findings.push(finding(requirement, &row));
            }
            obligations.rows.push(row);
        }
        obligations
    }
}
pub(super) fn validate_requirements(config: &Config) -> Result<()> {
    ensure!(
        !config.requirements.is_empty() && config.requirements.len() <= 128,
        "review requirements must contain 1..128 obligations"
    );
    let mut ids = std::collections::BTreeSet::new();
    for requirement in &config.requirements {
        ensure!(
            !requirement.id.trim().is_empty() && ids.insert(&requirement.id),
            "empty or duplicate review requirement id"
        );
        ensure!(
            rubric()["topics"].get(&requirement.topic).is_some(),
            "unknown review topic {}",
            requirement.topic
        );
        ensure!(
            (1..=365).contains(&requirement.max_age_days),
            "max_age_days must be 1..365"
        );
    }
    Ok(())
}
fn read_manifest(root: &Path, config: &Config, errors: &mut Vec<String>) -> Option<Manifest> {
    let path = match binding::local_path(root, &config.manifest) {
        Ok(path) => path,
        Err(error) => {
            errors.push(error.to_string());
            return None;
        }
    };
    if !path.exists() {
        return None;
    } // A missing record is a known unmet obligation, never an approval.
    match decode_manifest(root, config) {
        Ok(manifest) => Some(manifest),
        Err(error) => {
            errors.push(format!("invalid review manifest: {error:#}"));
            None
        }
    }
}
fn decode_manifest(root: &Path, config: &Config) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_slice(&binding::manifest_bytes(root, config)?)?;
    ensure!(
        manifest.schema_version == 1 && manifest.rubric_digest == rubric_digest(),
        "unsupported manifest version or stale rubric digest"
    );
    ensure!(manifest.records.len() <= 512, "too many review records");
    let mut ids = std::collections::BTreeSet::new();
    for record in &manifest.records {
        ensure!(
            ids.insert(&record.requirement_id),
            "duplicate review record for {}",
            record.requirement_id
        );
        ensure!(
            config
                .requirements
                .iter()
                .any(|requirement| requirement.id == record.requirement_id),
            "record references undeclared requirement"
        );
    }
    Ok(manifest)
}
fn obligation_state(
    requirement: &Requirement,
    record: Option<&Record>,
    snapshot: Option<&Binding>,
    manifest: Option<&Manifest>,
    now: OffsetDateTime,
    valid: bool,
) -> State {
    if !valid || rubric()["topics"].get(&requirement.topic).is_none() {
        return State::unsupported("invalid-review-contract");
    }
    let Some(snapshot) = snapshot else {
        return State::unsupported("unsupported-source-scope");
    };
    let Some(record) = record else {
        return State::unmet("missing-record");
    };
    if manifest.is_none() {
        return State::unsupported("invalid-manifest");
    }
    if let Some(state) =
        binding_state(requirement, record, snapshot).or_else(|| declaration_state(record))
    {
        return state;
    }
    match validity(record, requirement, now) {
        Ok(()) => State {
            name: if record.decision == Decision::NotApplicable {
                "not-applicable"
            } else {
                "accepted"
            },
            qualified: true,
            unsupported: false,
        },
        Err(state) => State::unmet(state),
    }
}
fn binding_state(requirement: &Requirement, record: &Record, snapshot: &Binding) -> Option<State> {
    if record.binding.algorithm != binding::ALGORITHM {
        return Some(State::unsupported("unsupported-binding-algorithm"));
    }
    if record.topic != requirement.topic
        || record.requirement_digest != requirement_digest(requirement)
    {
        return Some(State::unmet("stale-requirement"));
    }
    (record.binding != *snapshot).then(|| State::unmet("stale-source"))
}
fn declaration_state(record: &Record) -> Option<State> {
    if record.decision == Decision::PendingHuman {
        return Some(State::unmet("pending-human"));
    }
    if record.decision == Decision::ChangesRequested {
        return Some(State::unmet("changes-requested"));
    }
    if record.reviewer.kind != ReviewerKind::Human || record.reviewer.identity.trim().is_empty() {
        return Some(State::unmet("non-human-or-unidentified-decision"));
    }
    if record.rationale.trim().chars().count() < 80
        || record.rationale.split_whitespace().count() < 12
    {
        return Some(State::unmet("insufficient-rationale"));
    }
    None
}
fn validity(
    record: &Record,
    requirement: &Requirement,
    now: OffsetDateTime,
) -> std::result::Result<(), &'static str> {
    let parse =
        |value: Option<&str>| value.and_then(|value| crate::clock::parse_rfc3339(value).ok());
    let reviewed = parse(record.reviewed_at.as_deref()).ok_or("missing-or-invalid-review-time")?;
    let expires = parse(record.expires_at.as_deref()).ok_or("missing-or-invalid-expiry")?;
    if reviewed > now {
        return Err("future-review-time");
    }
    if expires <= reviewed
        || expires > reviewed + Duration::days(i64::from(requirement.max_age_days))
    {
        return Err("invalid-validity-window");
    }
    if expires <= now {
        return Err("expired");
    }
    if let Some(drafted) = record.drafted_at.as_deref()
        && parse(Some(drafted)).is_none_or(|drafted| drafted > reviewed)
    {
        return Err("invalid-or-future-draft-time");
    }
    Ok(())
}
fn finding(requirement: &Requirement, row: &Value) -> Value {
    let path = row["binding"]["files"][0]["path"].clone();
    json!({"id":format!("rqlens:design-review:{}",crate::util::stable_hash(&requirement.id)),"identity_version":"design-review-obligation-v1",
        "rule_id":RULE,"counting_unit":UNIT,"requirement_id":requirement.id,"topic":requirement.topic,"category":"human-review-obligation","severity":"warning","status":"incomplete",
        "path":path,"related_locations":row["binding"]["files"],"message":format!("Required human design review {} is unmet: {}",requirement.id,row["state"].as_str().unwrap_or("unknown")),
        "review_state":row["state"],"source":row["guidance"]["guides"][0]["url"],"evidence_kind":"declared-human-review-not-syntax-or-compiler-proof"})
}
