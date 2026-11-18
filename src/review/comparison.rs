use crate::config::LensConfig;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Hash of the configuration under which finding IDs are comparable.
pub(super) fn analysis_identity(config: &LensConfig) -> String {
    let profile = json!({"generator": env!("CARGO_PKG_VERSION"), "identity": "source-anchor-v1", "model": crate::measurement::MODEL_VERSION,
        "architecture": config.architecture, "verification": config.verification, "identity_resolution": config.identity_resolution,
        "source_roots": config.source_roots.iter().map(|root| crate::util::project_relative_path(&config.project_root, root)).collect::<Vec<_>>()});
    crate::util::stable_hash(&profile.to_string())
}

pub(super) fn collect_ids(value: &Value, ids: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => {
            for value in items {
                collect_ids(value, ids);
            }
        }
        Value::Object(item) => {
            if item.get("rule_id").and_then(Value::as_str).is_some()
                && let Some(id) = item.get("id").and_then(Value::as_str)
            {
                ids.insert(id.to_string());
            }
            for value in item.values() {
                collect_ids(value, ids);
            }
        }
        _ => {}
    }
}
