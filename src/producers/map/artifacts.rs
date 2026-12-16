use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::LensConfig;
use crate::evidence::{InputStatus, state_in};
use crate::facts::{FileFacts, ModuleGraph, ModuleInfo};
use crate::measurement::source_confidence_from_inventory;
use crate::risk_model::{
    ArchitectureRiskInputs, ArchitectureRiskScores, ChangeFacts, CorrectnessFacts,
    architecture_risk_scores,
};
use crate::schema::{Leverage, Locality, ModuleHotspot};
use crate::store::{Table, Transaction};

mod history;
mod indices;
mod topology;

use history::{GitHistoryIndex, git_history_facts};
pub(crate) use indices::CorrectnessIndex;
use topology::{cycle_modules, is_layer_violation, layer_violations};

pub(super) struct ArtifactRead {
    name: &'static str,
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
        evidence: &Transaction<'_>,
    ) -> Self {
        let artifacts = MapArtifacts::load(fingerprint, evidence);
        Self {
            artifacts,
            git_history: git_history_facts(config, graph),
            cycle_modules: cycle_modules(&graph.dependencies),
            layer_violations: layer_violations(graph),
        }
    }

    pub(crate) fn inputs(&self) -> Vec<crate::schema::MapInput> {
        self.artifacts.inputs(&self.git_history)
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

    pub(crate) fn history_for(&self, module: &str) -> history::GitCounts {
        self.git_history.counts_for(module)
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
        let mut correctness =
            self.artifacts.correctness.as_ref().map(|correctness| {
                correctness.for_module_identity(&module.key, &module.module_key)
            });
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
        .get(&module.key)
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
    pub(crate) fn load(fingerprint: &Value, evidence: &Transaction<'_>) -> Self {
        let digest = fingerprint["digest"].as_str().unwrap_or_default();
        let correctness_tool = correctness_tool(evidence, digest);
        let hotspot_read = stored_read(evidence, "hotspots", true, digest);
        let correctness_read = stored_read(evidence, correctness_tool, true, digest);
        let locality_read = stored_read(evidence, "locality", true, digest);
        let leverage_read = stored_read(evidence, "leverage", true, digest);
        let coverage_read = stored_read(evidence, "coverage", false, digest);
        let present = |read: &ArtifactRead| read.status != "missing";
        let hotspots =
            present(&hotspot_read).then(|| module_index::<ModuleHotspot>(evidence, "hotspots"));
        let correctness =
            present(&correctness_read).then(|| CorrectnessIndex::load(evidence, correctness_tool));
        let locality = present(&locality_read)
            .then(|| module_index::<Locality>(evidence, "locality").unwrap_or_default());
        let leverage = present(&leverage_read)
            .then(|| module_index::<Leverage>(evidence, "leverage").unwrap_or_default());
        let coverage = (coverage_read.status == "available").then(|| {
            indices::coverage_index(
                &crate::evidence::coverage::file_metrics(evidence).unwrap_or_default(),
            )
        });
        Self {
            hotspots: hotspots.flatten(),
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

    pub(crate) fn inputs(&self, git_history: &GitHistoryIndex) -> Vec<crate::schema::MapInput> {
        self.reads
            .iter()
            .map(|read| crate::schema::MapInput {
                name: read.name.to_string(),
                status: read.status.to_string(),
                required: read.required,
                reason: read.reason.clone(),
            })
            .chain(std::iter::once(git_history.input()))
            .collect()
    }
}

/// The tool whose correctness evidence the map reads: executed evidence wins
/// over a static inventory.
fn correctness_tool(evidence: &Transaction<'_>, digest: &str) -> &'static str {
    ["correctness-run", "correctness"]
        .into_iter()
        .find(|tool| state_in(evidence, tool, digest).status != InputStatus::Missing)
        .unwrap_or("correctness-run")
}

/// A stored row that scores one module.
trait ModuleScore: Table {
    /// The module's id and key, with its score when known.
    fn module_score(self) -> Option<(String, String, f64)>;
}

impl ModuleScore for ModuleHotspot {
    fn module_score(self) -> Option<(String, String, f64)> {
        Some((self.module_id, self.module_key, self.score?))
    }
}

impl ModuleScore for Locality {
    fn module_score(self) -> Option<(String, String, f64)> {
        Some((
            self.identity.module_id,
            self.identity.module_key,
            self.locality_risk,
        ))
    }
}

impl ModuleScore for Leverage {
    fn module_score(self) -> Option<(String, String, f64)> {
        Some((
            self.identity.module_id,
            self.identity.module_key,
            self.pressure_score,
        ))
    }
}

/// Module scores from `tool`'s rows of `T`, by module id and by module key;
/// `None` when the rows cannot be read.
fn module_index<T: ModuleScore>(
    evidence: &Transaction<'_>,
    tool: &str,
) -> Option<BTreeMap<String, f64>> {
    let rows = evidence.rows::<T>(tool).ok()?;
    let scores = rows.into_iter().filter_map(T::module_score);
    Some(
        scores
            .flat_map(|(id, key, score)| [(id, score), (key, score)])
            .collect(),
    )
}

/// Status of a tool published as typed rows, as a map input.
fn stored_read(
    evidence: &Transaction<'_>,
    tool: &'static str,
    required: bool,
    digest: &str,
) -> ArtifactRead {
    let state = state_in(evidence, tool, digest);
    ArtifactRead {
        name: tool,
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
