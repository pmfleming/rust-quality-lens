use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;

use super::FailPolicy;
use crate::config::{LensConfig, PolicyRuleLevel};
use crate::contracts::{ArtifactHeader, InputState, InputStatus, validate_artifact};
use crate::evidence::Evidence;
use crate::tool::MeasureTool;

/// JSON artifacts not yet stored as tables; read until their producers move.
const FILE_TOOLS: [(&str, &str); 3] = [
    ("performance", "performance.json"),
    ("repository-outcomes", "repository_outcomes.json"),
    ("operational-evidence", "operational_evidence.json"),
];

#[derive(Default)]
pub(super) struct Inputs {
    pub(super) documents: BTreeMap<String, Value>,
    /// Availability keyed by tool name.
    pub(super) status: BTreeMap<String, InputState>,
}

/// Tool that publishes a legacy artifact file name.
pub(super) fn tool_for_file(file: &str) -> Option<String> {
    MeasureTool::schema_tools()
        .into_iter()
        .find(|tool| tool.output_file() == file)
        .map(|tool| tool.name())
        .or_else(|| {
            FILE_TOOLS
                .iter()
                .find(|(_, name)| *name == file)
                .map(|(tool, _)| (*tool).to_string())
        })
}

impl Inputs {
    pub(super) fn load(config: &LensConfig, evidence: &Evidence) -> Self {
        let mut inputs = Self::default();
        for tool in MeasureTool::schema_tools() {
            let file = tool.output_file();
            if let Ok((document, _)) = read_document(config, file) {
                inputs.documents.insert(file.to_string(), document);
            }
            inputs
                .status
                .insert(tool.name(), evidence.state(&tool.name()));
        }
        let current = config.input_fingerprint();
        for (tool, file) in FILE_TOOLS {
            let state = match read_document(config, file) {
                Ok((document, header)) => {
                    let state = document_state(file, &document, &header, &current);
                    inputs.documents.insert(file.to_string(), document);
                    state
                }
                Err(state) => state,
            };
            inputs.status.insert(tool.to_string(), state);
        }
        inputs
    }

    pub(super) fn failures(
        &self,
        config: &LensConfig,
        policies: &[FailPolicy],
        evidence: &Evidence,
    ) -> Vec<Value> {
        let mut failures = Vec::new();
        for policy in policies {
            for tool in required_tools(policy) {
                self.require(policy.as_str(), &tool, &mut failures);
            }
            failures.extend(self.semantic_failure(policy, evidence));
        }
        if config
            .architecture
            .rules
            .iter()
            .any(|rule| rule.level == PolicyRuleLevel::Error)
        {
            self.require("architecture-rules", "architecture-rules", &mut failures);
        }
        // Configured rules use rule_unavailability's explicit contract mapping.
        // Unknown IDs abstain there; --fail-on partial remains the global gate.
        failures
    }

    pub(super) fn rule_unavailability(
        &self,
        config: &LensConfig,
        rule: &str,
        evidence: &Evidence,
    ) -> Option<String> {
        if rule == crate::design_review::RULE {
            return crate::design_review::evaluate(config).unavailable;
        }
        if let Some(file) = crate::findings::api::artifact(rule) {
            let Some(document) = self.documents.get(file) else {
                return Some(format!("{file}: missing/invalid API evidence"));
            };
            return crate::findings::api::unavailability(config, rule, document);
        }
        let Ok(contracts) =
            serde_json::from_str::<Value>(include_str!("../../contracts/blocking-rules.json"))
        else {
            return Some("The blocking-rule contract inventory is malformed".into());
        };
        let architecture = config
            .architecture
            .rules
            .iter()
            .find(|entry| entry.id == rule);
        if architecture.is_some_and(|entry| {
            entry.level == PolicyRuleLevel::Off || contracts["rules"].get(rule).is_some()
        }) {
            return Some(
                "The architecture check is disabled or its ID collides with a native rule".into(),
            );
        }
        let family = contracts["rules"][rule]
            .as_str()
            .or_else(|| architecture.map(|_| "architecture"));
        let Some(tool) = family
            .and_then(|name| contracts["families"][name]["artifact"].as_str())
            .and_then(tool_for_file)
        else {
            return Some("No supported per-rule evaluation coverage; finding absence is not a negative result".into());
        };
        let state = &self.status[&tool];
        if state.status != InputStatus::Available {
            return Some(format!("{tool}: {:?}", state.status));
        }
        if rule == crate::testing_policy::REQUIRED_OWNER_RULE {
            return crate::testing_policy::required_owner_unavailability(
                &self
                    .documents
                    .get("test_quality.json")
                    .map_or(Value::Null, |document| document["data"].clone()),
            );
        }
        if tool == "practices" {
            let checks = evidence.checks().unwrap_or_default();
            let matching = checks
                .iter()
                .filter(|check| check.rule_id == rule)
                .collect::<Vec<_>>();
            if matching.is_empty() || matching.iter().any(|check| !check.executed()) {
                return Some("The practice check is absent, disabled, unavailable or has an unknown execution status".into());
            }
        }
        None
    }

    fn semantic_failure(&self, policy: &FailPolicy, evidence: &Evidence) -> Option<Value> {
        let run = evidence
            .rows::<crate::schema::TestRun>("correctness-run")
            .ok()
            .and_then(|mut rows| rows.pop());
        let (tool, reason) = match policy {
            FailPolicy::TestFailure
                if run.as_ref().is_some_and(|run| {
                    run.run_status.as_deref() != Some("passed") || run.unknown != 0
                }) =>
            {
                (
                    "correctness-run",
                    "test execution must be observed and all test statuses known",
                )
            }
            FailPolicy::Threshold if self.documents.get("map.json").is_some_and(unknown_scores) => {
                ("map", "one or more modules have unknown scores")
            }
            _ => return None,
        };
        Some(
            json!({"policy": policy.as_str(), "artifact": tool, "status": "partial", "reason": reason}),
        )
    }

    fn require(&self, policy: &str, tool: &str, failures: &mut Vec<Value>) {
        let missing = InputState::new(InputStatus::Missing, None);
        let status = self.status.get(tool).unwrap_or(&missing);
        if status.status != InputStatus::Available {
            failures.push(json!({"policy": policy, "artifact": tool, "status": status.status, "reason": status.reason}));
        }
    }
}

fn required_tools(policy: &FailPolicy) -> Vec<String> {
    match policy {
        FailPolicy::Partial => MeasureTool::all_tools()
            .iter()
            .map(MeasureTool::name)
            .collect(),
        FailPolicy::TestFailure => vec!["correctness-run".into()],
        FailPolicy::PracticeFailure => vec!["practices".into()],
        FailPolicy::ReliabilityFinding => vec!["reliability".into()],
        FailPolicy::OperationalFailure => vec!["operational-evidence".into()],
        FailPolicy::Threshold => vec!["map".into()],
    }
}

fn unknown_scores(map: &Value) -> bool {
    map["data"]["graph"]["nodes"]
        .as_array()
        .is_some_and(|nodes| {
            nodes
                .iter()
                .any(|node| !node["data"]["total_score"].is_number())
        })
}

// Failed reads/validation have no usable document; stale but valid documents
// remain available for diagnostics, classified separately by document_state.
fn read_document(config: &LensConfig, file: &str) -> Result<(Value, ArtifactHeader), InputState> {
    let text = fs::read_to_string(config.output_dir.join(file)).map_err(|error| {
        let status = if error.kind() == std::io::ErrorKind::NotFound {
            InputStatus::Missing
        } else {
            InputStatus::Unreadable
        };
        InputState::new(status, Some(error.to_string()))
    })?;
    let document = serde_json::from_str(&text)
        .map_err(|error| InputState::new(InputStatus::Unreadable, Some(error.to_string())))?;
    let header = validate_artifact(file, &document)
        .map_err(|error| InputState::new(InputStatus::Incompatible, Some(error.to_string())))?;
    Ok((document, header))
}

fn document_state(
    file: &str,
    document: &Value,
    header: &ArtifactHeader,
    current: &Value,
) -> InputState {
    if file == "operational_evidence.json"
        && let Err(error) = crate::telemetry::validate_freshness(document, chrono::Utc::now())
    {
        return InputState::new(InputStatus::Stale, Some(error.to_string()));
    }
    use crate::fingerprint::Freshness;
    let status = match crate::fingerprint::freshness(document, current) {
        Freshness::Stale => InputStatus::Stale,
        Freshness::Incomplete => InputStatus::Partial,
        Freshness::Current if !header.measurement_confidence.is_complete() => InputStatus::Partial,
        Freshness::Current => InputStatus::Available,
    };
    InputState::new(status, None)
}
