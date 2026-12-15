//! Stable API rule capabilities and projection; no inference from arbitrary lint absence.
mod native;
pub(crate) mod profile;
use crate::config::LensConfig;
use serde_json::Value;

pub(crate) const DOCS_RULE: &str = "rust.api.public-docs";
pub(crate) const DOCS_UNIT: &str = "source-file-with-missing-authored-public-documentation";

pub(crate) fn contract_digest() -> String {
    crate::util::stable_hash(include_str!("../../contracts/blocking-rules.json"))
}

pub(crate) fn contracts() -> Value {
    serde_json::from_str(include_str!("../../contracts/blocking-rules.json")).unwrap_or(Value::Null)
}
/// The tool whose evidence evaluates an API rule.
pub(crate) fn tool(rule: &str) -> Option<&'static str> {
    if rule == DOCS_RULE {
        Some("api-health")
    } else if contracts()["profile_rules"].get(rule).is_some() {
        Some("practices")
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

/// Why `rule` cannot be evaluated from `document`, if it cannot: first,
/// whether `document` was produced from the inputs `current` fingerprints.
pub(crate) fn unavailability(
    config: &LensConfig,
    current: &Value,
    rule: &str,
    document: &Value,
) -> Option<String> {
    if crate::fingerprint::freshness(document, current) != crate::fingerprint::Freshness::Current {
        return Some("API evidence has stale/incomplete provenance".into());
    }
    if rule == DOCS_RULE {
        native::unavailability(&config.policy, document)
    } else {
        profile::unavailability(config, rule, document)
    }
}
