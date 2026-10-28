//! Stable API rule capabilities and projection; no inference from arbitrary lint absence.
mod native;
pub(crate) mod profile;
use crate::config::LensConfig;
use serde_json::{Value, json};

pub(crate) const DOCS_RULE: &str = "rust.api.public-docs";
pub(crate) const DOCS_UNIT: &str = "source-file-with-missing-authored-public-documentation";

pub(crate) fn contract_digest() -> String {
    crate::util::stable_hash(include_str!("../../contracts/blocking-rules.json"))
}

pub(crate) fn contracts() -> Value {
    serde_json::from_str(include_str!("../../contracts/blocking-rules.json")).unwrap_or(Value::Null)
}
pub(crate) fn artifact(rule: &str) -> Option<&'static str> {
    if rule == DOCS_RULE {
        Some("api_health.json")
    } else if contracts()["profile_rules"].get(rule).is_some() {
        Some("rust_practices.json")
    } else {
        None
    }
}

pub(crate) fn counting_unit(rule: &str) -> Option<String> {
    if rule == DOCS_RULE {
        Some(DOCS_UNIT.into())
    } else {
        contracts()["profile_rules"][rule]["counting_unit"]
            .as_str()
            .map(str::to_string)
    }
}

pub(crate) fn unavailability(config: &LensConfig, rule: &str, document: &Value) -> Option<String> {
    if crate::fingerprint::freshness(document, &config.input_fingerprint())
        != crate::fingerprint::Freshness::Current
    {
        return Some("API evidence has stale/incomplete provenance".into());
    }
    if rule == DOCS_RULE {
        native::unavailability(config, document)
    } else {
        profile::unavailability(config, rule, document)
    }
}

pub(crate) fn coverage_view(
    config: &LensConfig,
    documents: &std::collections::BTreeMap<String, Value>,
) -> Value {
    let registry = contracts();
    let rules = std::iter::once(DOCS_RULE).chain(
        registry["profile_rules"]
            .as_object()
            .into_iter()
            .flat_map(|rules| rules.keys().map(String::as_str)),
    );
    rules.map(|rule| {
        let document = artifact(rule).and_then(|file| documents.get(file));
        let reason = document.map_or_else(|| Some("required evidence missing".into()), |document| unavailability(config, rule, document));
        (rule.to_string(), json!({"counting_unit": counting_unit(rule), "evaluation_complete": reason.is_none(), "reason": reason}))
    }).collect::<serde_json::Map<String, Value>>().into()
}
