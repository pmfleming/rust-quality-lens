use crate::config::LensConfig;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) fn snapshot(config: &LensConfig, measurements: &[Value], complete: bool) -> Value {
    let profile = json!({"generator": env!("CARGO_PKG_VERSION"), "identity": "source-anchor-v1", "model": crate::measurement::MODEL_VERSION,
        "architecture": config.architecture, "verification": config.verification, "identity_resolution": config.identity_resolution,
        "source_roots": config.source_roots.iter().map(|root| crate::util::project_relative_path(&config.project_root, root)).collect::<Vec<_>>()});
    let mut ids = BTreeSet::new();
    for value in measurements {
        collect_ids(value, &mut ids);
    }
    json!({"version": 1, "analysis_identity": crate::util::stable_hash(&profile.to_string()), "complete": complete, "finding_ids": ids})
}

fn collect_ids(value: &Value, ids: &mut BTreeSet<String>) {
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
