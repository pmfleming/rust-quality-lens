//! Profile results as typed rows.
use crate::measurement::Rows;
use crate::schema::{
    CompatibilityResult, ResourceArtifact, ResourceBudget, ResourceMetric, ResourceObservation,
    ResourceResult,
};
use serde_json::Value;

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn optional(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn limitations(row: &Value) -> String {
    let confidence = &row["measurement_confidence"];
    ["missing_input", "unsupported_pattern", "stale_input"]
        .iter()
        .flat_map(|key| confidence[*key].as_array().cloned().unwrap_or_default())
        .map(|item| item.as_str().map_or_else(|| item.to_string(), String::from))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn add(compatibility: &[Value], resources: &[Value], rows: &mut Rows) {
    rows.add(
        compatibility
            .iter()
            .map(|row| CompatibilityResult {
                profile_id: text(&row["id"]),
                operation: optional(&row["profile"]["operation"]).unwrap_or_else(|| "build".into()),
                toolchain: text(&row["profile"]["toolchain"]),
                resolved_toolchain: optional(&row["resolved_toolchain"]),
                target: optional(&row["profile"]["target"]),
                status: text(&row["status"]),
                executed: row["executed"] == true,
                compilation_confirmed: row["compilation_confirmed"] == true,
                compiler: optional(&row["compiler"]),
                cargo: optional(&row["cargo"]),
                complete: row["measurement_confidence"]["complete"] == true,
                limitations: limitations(row),
            })
            .collect::<Vec<_>>(),
    );
    let mut results = Vec::new();
    let mut observations = Vec::new();
    let mut metrics = Vec::new();
    let mut budgets = Vec::new();
    let mut artifacts = Vec::new();
    for row in resources {
        let id = text(&row["id"]);
        results.push(ResourceResult {
            profile_id: id.clone(),
            kind: text(&row["profile"]["kind"]),
            status: text(&row["status"]),
            profiler: optional(&row["profiler"]),
            complete: row["measurement_confidence"]["complete"] == true,
            limitations: limitations(row),
        });
        for observation in row["observations"].as_array().into_iter().flatten() {
            let iteration = observation["iteration"].as_u64().unwrap_or_default();
            observations.push(ResourceObservation {
                profile_id: id.clone(),
                phase: text(&observation["phase"]),
                iteration,
                command_status: optional(&observation["command"]["status"]),
                duration_ms: observation["command"]["duration_ms"].as_u64(),
            });
            for (metric, value) in observation["metrics"].as_object().into_iter().flatten() {
                if let Some(value) = value.as_f64() {
                    metrics.push(ResourceMetric {
                        profile_id: id.clone(),
                        iteration,
                        metric: metric.clone(),
                        value,
                    });
                }
            }
            for budget in observation["budgets"].as_array().into_iter().flatten() {
                budgets.push(ResourceBudget {
                    profile_id: id.clone(),
                    iteration,
                    metric: text(&budget["metric"]),
                    maximum: budget["maximum"].as_f64().unwrap_or_default(),
                    observed: budget["observed"].as_f64(),
                    status: text(&budget["status"]),
                });
            }
            for artifact in observation["artifacts"].as_array().into_iter().flatten() {
                artifacts.push(ResourceArtifact {
                    profile_id: id.clone(),
                    iteration,
                    package_id: text(&artifact["package_id"]),
                    target: text(&artifact["target"]),
                    kind: optional(&artifact["kind"]).unwrap_or_default(),
                    path: text(&artifact["path"]),
                    bytes: artifact["bytes"].as_u64().unwrap_or_default(),
                });
            }
        }
    }
    rows.add(results)
        .add(observations)
        .add(metrics)
        .add(budgets)
        .add(artifacts);
}
