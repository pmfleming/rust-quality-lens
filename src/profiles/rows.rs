//! Profile results as typed rows.
use crate::measurement::Rows;
use crate::measurement::field::{each, optional, text};
use crate::schema::{
    CompatibilityResult, ResourceArtifact, ResourceBudget, ResourceMetric, ResourceObservation,
    ResourceResult,
};
use serde_json::Value;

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
    let mut tables = Resources::default();
    for row in resources {
        tables.profile(row);
    }
    rows.add(tables.results)
        .add(tables.observations)
        .add(tables.metrics)
        .add(tables.budgets)
        .add(tables.artifacts);
}

/// Resource-profile tables, filled one profile and observation at a time.
#[derive(Default)]
struct Resources {
    results: Vec<ResourceResult>,
    observations: Vec<ResourceObservation>,
    metrics: Vec<ResourceMetric>,
    budgets: Vec<ResourceBudget>,
    artifacts: Vec<ResourceArtifact>,
}

impl Resources {
    fn profile(&mut self, row: &Value) {
        let id = text(&row["id"]);
        self.results.push(ResourceResult {
            profile_id: id.clone(),
            kind: text(&row["profile"]["kind"]),
            status: text(&row["status"]),
            profiler: optional(&row["profiler"]),
            complete: row["measurement_confidence"]["complete"] == true,
            limitations: limitations(row),
        });
        for observation in each(&row["observations"]) {
            self.observation(&id, observation);
        }
    }

    fn observation(&mut self, id: &str, observation: &Value) {
        let iteration = observation["iteration"].as_u64().unwrap_or_default();
        self.observations.push(ResourceObservation {
            profile_id: id.into(),
            phase: text(&observation["phase"]),
            iteration,
            command_status: optional(&observation["command"]["status"]),
            duration_ms: observation["command"]["duration_ms"].as_u64(),
        });
        let metrics = observation["metrics"].as_object().into_iter().flatten();
        self.metrics.extend(metrics.filter_map(|(metric, value)| {
            Some(ResourceMetric {
                profile_id: id.into(),
                iteration,
                metric: metric.clone(),
                value: value.as_f64()?,
            })
        }));
        self.budgets
            .extend(each(&observation["budgets"]).map(|budget| ResourceBudget {
                profile_id: id.into(),
                iteration,
                metric: text(&budget["metric"]),
                maximum: budget["maximum"].as_f64().unwrap_or_default(),
                observed: budget["observed"].as_f64(),
                status: text(&budget["status"]),
            }));
        self.artifacts.extend(
            each(&observation["artifacts"]).map(|artifact| ResourceArtifact {
                profile_id: id.into(),
                iteration,
                package_id: text(&artifact["package_id"]),
                target: text(&artifact["target"]),
                kind: optional(&artifact["kind"]).unwrap_or_default(),
                path: text(&artifact["path"]),
                bytes: artifact["bytes"].as_u64().unwrap_or_default(),
            }),
        );
    }
}
