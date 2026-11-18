use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::LensConfig;
use crate::facts::{FileFacts, ModuleGraph, ModuleInfo};
use crate::measurement::source_confidence_from_inventory;
use crate::risk_model::{
    ArchitectureRiskInputs, ArchitectureRiskScores, ChangeFacts, CorrectnessFacts,
    architecture_risk_scores,
};
use crate::util::normalize_slashes;

mod history;
mod indices;
mod topology;

use history::{GitHistoryIndex, git_history_facts};
pub(crate) use indices::CorrectnessIndex;
use topology::{cycle_modules, is_layer_violation, layer_violations};

pub(super) struct ArtifactRead {
    name: &'static str,
    path: PathBuf,
    required: bool,
    status: &'static str,
    reason: Option<String>,
}

pub(crate) struct MapEvidence {
    pub(crate) artifacts: MapArtifacts,
    git_history: GitHistoryIndex,
    cycle_modules: std::collections::BTreeSet<String>,
    layer_violations: BTreeMap<String, usize>,
}

impl MapEvidence {
    pub(crate) fn load(
        config: &LensConfig,
        graph: &ModuleGraph,
        fingerprint: &Value,
        output_dir: &std::path::Path,
        evidence: &crate::store::Transaction<'_>,
    ) -> Self {
        let mut artifacts = MapArtifacts::load(fingerprint, evidence);
        for read in &mut artifacts.reads {
            read.path = output_dir.join(read.name);
        }
        Self {
            artifacts,
            git_history: git_history_facts(config, graph),
            cycle_modules: cycle_modules(&graph.dependencies),
            layer_violations: layer_violations(graph),
        }
    }

    pub(crate) fn status_json(&self) -> Value {
        self.artifacts.status_json(&self.git_history)
    }

    pub(crate) fn measurement_confidence(&self, paths: &[PathBuf], facts: &[FileFacts]) -> Value {
        map_measurement_confidence(paths, facts, &self.artifacts, &self.git_history)
    }

    pub(crate) fn change_for(
        &self,
        module: &str,
        correctness: Option<&CorrectnessFacts>,
    ) -> Option<ChangeFacts> {
        self.git_history.for_module(module, correctness)
    }

    pub(crate) fn history_for(&self, module: &str) -> Value {
        self.git_history.raw_for_module(module)
    }

    pub(crate) fn in_cycle(&self, module: &str) -> bool {
        self.cycle_modules.contains(module)
    }

    pub(crate) fn violation_count(&self, module: &str) -> usize {
        self.layer_violations
            .get(module)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn is_layer_violation(&self, source: &str, target: &str) -> bool {
        is_layer_violation(source, target)
    }

    pub(crate) fn risk_scores(
        &self,
        graph: &ModuleGraph,
        module: &ModuleInfo,
    ) -> ArchitectureRiskScores {
        let (outbound, inbound) = graph.dependency_counts(&module.key);
        let mut correctness = self
            .artifacts
            .correctness
            .as_ref()
            .map(|correctness| correctness.for_module_identity(&module.id, &module.module_key));
        if let Some(coverage) = self
            .artifacts
            .coverage
            .as_ref()
            .and_then(|coverage| module_metric(coverage, module))
        {
            correctness
                .get_or_insert_with(Default::default)
                .line_coverage_percent = Some(coverage);
        }
        architecture_risk_scores(ArchitectureRiskInputs {
            is_entrypoint: module.is_entrypoint,
            sloc: module.source_nonblank_line_count,
            public_api_count: module.public_api_count,
            outbound_dependencies: outbound,
            inbound_dependencies: inbound,
            complexity_score: self
                .artifacts
                .hotspots
                .as_ref()
                .and_then(|hotspots| module_metric(hotspots, module)),
            change: self.change_for(&module.key, correctness.as_ref()),
            correctness,
            locality_risk: self
                .artifacts
                .locality
                .as_ref()
                .map(|locality| module_metric(locality, module).unwrap_or_default()),
            leverage_pressure: self
                .artifacts
                .leverage
                .as_ref()
                .map(|leverage| module_metric(leverage, module).unwrap_or_default()),
            layer_violations: self.violation_count(&module.key),
            in_cycle: self.in_cycle(&module.key),
        })
    }
}

pub(crate) fn module_metric(metrics: &BTreeMap<String, f64>, module: &ModuleInfo) -> Option<f64> {
    metrics
        .get(&module.id)
        .or_else(|| metrics.get(&module.module_key))
        .copied()
}

pub(crate) struct MapArtifacts {
    pub(crate) hotspots: Option<BTreeMap<String, f64>>,
    pub(crate) correctness: Option<CorrectnessIndex>,
    pub(crate) locality: Option<BTreeMap<String, f64>>,
    pub(crate) leverage: Option<BTreeMap<String, f64>>,
    pub(crate) coverage: Option<BTreeMap<String, f64>>,
    reads: Vec<ArtifactRead>,
}

impl MapArtifacts {
    pub(crate) fn load(fingerprint: &Value, evidence: &crate::store::Transaction<'_>) -> Self {
        let digest = fingerprint["digest"].as_str().unwrap_or_default();
        let hotspot_read = stored_read(evidence, "hotspots", "hotspots.json", true, digest);
        // Executed correctness evidence wins over a static inventory.
        let correctness_tool = ["correctness-run", "correctness"]
            .into_iter()
            .find(|tool| {
                crate::evidence::state_in(evidence, tool, digest).status
                    != crate::contracts::InputStatus::Missing
            })
            .unwrap_or("correctness-run");
        let correctness_read = stored_read(
            evidence,
            correctness_tool,
            "correctness_review.json",
            true,
            digest,
        );
        let locality_read =
            stored_read(evidence, "locality", "locality_metrics.json", true, digest);
        let leverage_read =
            stored_read(evidence, "leverage", "leverage_metrics.json", true, digest);
        let coverage_read = stored_read(evidence, "coverage", "coverage.json", false, digest);
        let hotspots = (hotspot_read.status != "missing")
            .then(|| {
                evidence
                    .rows::<crate::schema::ModuleHotspot>("hotspots")
                    .ok()
            })
            .flatten()
            .map(|rows| indices::hotspot_index(&rows));
        let correctness = (correctness_read.status != "missing").then(|| {
            CorrectnessIndex::from_rows(
                &evidence
                    .rows::<crate::schema::TestCase>(correctness_tool)
                    .unwrap_or_default(),
                evidence
                    .rows::<crate::schema::TestRun>(correctness_tool)
                    .unwrap_or_default()
                    .first(),
            )
        });
        let locality = (locality_read.status != "missing").then(|| {
            indices::module_index(
                evidence
                    .rows::<crate::schema::Locality>("locality")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|row| (row.module_id, row.module_key, row.locality_risk)),
            )
        });
        let leverage = (leverage_read.status != "missing").then(|| {
            indices::module_index(
                evidence
                    .rows::<crate::schema::Leverage>("leverage")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|row| (row.module_id, row.module_key, row.pressure_score)),
            )
        });
        let coverage = (coverage_read.status == "available").then(|| {
            indices::coverage_index(
                &crate::producers::coverage::Stored::load(evidence, fingerprint).files,
            )
        });
        Self {
            hotspots,
            correctness,
            locality,
            leverage,
            coverage,
            reads: vec![
                hotspot_read,
                correctness_read,
                locality_read,
                leverage_read,
                coverage_read,
            ],
        }
    }

    pub(crate) fn status_json(&self, git_history: &GitHistoryIndex) -> Value {
        let mut status = serde_json::Map::new();
        for read in &self.reads {
            status.insert(read.name.to_string(), read.status_json());
        }
        status.insert("git_history".to_string(), git_history.status_json());
        Value::Object(status)
    }
}

impl ArtifactRead {
    fn status_json(&self) -> Value {
        json!({
            "status": self.status,
            "required": self.required,
            "path": normalize_slashes(&self.path),
            "reason": self.reason,
        })
    }
}

pub(super) fn artifact_payload(value: &Value) -> &Value {
    value
        .get("records")
        .or_else(|| value.get("data"))
        .unwrap_or(value)
}

/// Status of a tool published as typed rows, as a map input.
fn stored_read(
    evidence: &crate::store::Transaction<'_>,
    tool: &str,
    name: &'static str,
    required: bool,
    digest: &str,
) -> ArtifactRead {
    use crate::contracts::InputStatus;
    let state = crate::evidence::state_in(evidence, tool, digest);
    ArtifactRead {
        name,
        path: PathBuf::from(crate::store::FILE_NAME),
        required,
        status: match state.status {
            InputStatus::Available => "available",
            InputStatus::Missing => "missing",
            InputStatus::Stale => "stale",
            _ => "partial",
        },
        reason: state.reason,
    }
}

pub(crate) fn map_measurement_confidence(
    paths: &[PathBuf],
    facts: &[FileFacts],
    artifacts: &MapArtifacts,
    git_history: &GitHistoryIndex,
) -> Value {
    let mut confidence = source_confidence_from_inventory(paths, facts);
    let Some(object) = confidence.as_object_mut() else {
        return confidence;
    };
    let has_missing = push_artifact_inputs(
        object,
        "missing_input",
        artifacts
            .reads
            .iter()
            .filter(|read| {
                matches!(read.status, "missing" | "incompatible" | "unreadable") && read.required
            })
            .map(|read| read.name),
    ) || push_git_missing(object, git_history);
    let has_stale = push_artifact_inputs(
        object,
        "stale_input",
        artifacts
            .reads
            .iter()
            .filter(|read| read.status == "stale")
            .map(|read| read.name),
    );
    let has_partial_artifact = push_artifact_inputs(
        object,
        "unsupported_pattern",
        artifacts
            .reads
            .iter()
            .filter(|read| read.status == "partial" && read.required)
            .map(|read| read.name),
    );
    let partial = object["partial"] == true
        || has_missing
        || has_stale
        || has_partial_artifact
        || object["unsupported_pattern"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
    object.insert("complete".to_string(), Value::Bool(!partial));
    object.insert("partial".to_string(), Value::Bool(partial));
    confidence
}

fn push_artifact_inputs<'a>(
    object: &mut serde_json::Map<String, Value>,
    key: &str,
    names: impl Iterator<Item = &'a str>,
) -> bool {
    let Some(items) = object
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
    else {
        return false;
    };
    let start_len = items.len();
    items.extend(names.map(|name| Value::String(name.to_string())));
    items.len() > start_len
}

fn push_git_missing(
    object: &mut serde_json::Map<String, Value>,
    git_history: &GitHistoryIndex,
) -> bool {
    if git_history.is_available() {
        return false;
    }
    push_artifact_inputs(object, "missing_input", ["git_history"].into_iter())
}
