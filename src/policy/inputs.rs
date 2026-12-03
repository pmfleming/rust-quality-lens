use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::FailPolicy;
use crate::config::{LensConfig, PolicyRuleLevel};
use crate::contracts::{InputState, InputStatus};
use crate::evidence::Evidence;
use crate::tool::MeasureTool;

/// Evidence collected by commands other than `measure`.
const SIDE_TOOLS: [&str; 3] = ["performance", "repository-outcomes", "operational-evidence"];

#[derive(Default)]
pub(super) struct Inputs {
    /// Availability keyed by tool name.
    pub(super) status: BTreeMap<String, InputState>,
}

/// Tool that published a contract's legacy artifact file name.
pub(super) fn tool_for_file(file: &str) -> Option<String> {
    MeasureTool::schema_tools()
        .into_iter()
        .find(|tool| tool.output_file() == file)
        .map(|tool| tool.name())
}

impl Inputs {
    pub(super) fn load(evidence: &Evidence) -> Self {
        let mut inputs = Self::default();
        let tools = MeasureTool::schema_tools()
            .into_iter()
            .map(|tool| tool.name())
            .chain(SIDE_TOOLS.map(String::from));
        for tool in tools {
            let state = evidence.state(&tool);
            inputs.status.insert(tool, state);
        }
        // Telemetry also ages out by wall clock, independent of inputs.
        let window = evidence
            .rows::<crate::schema::TelemetryWindow>("operational-evidence")
            .unwrap_or_default();
        if let Some(window) = window.first()
            && let Err(error) = crate::telemetry::validate_freshness(window, crate::clock::now())
        {
            inputs.status.insert(
                "operational-evidence".into(),
                InputState::new(InputStatus::Stale, Some(error.to_string())),
            );
        }
        inputs
    }

    /// Measure tools whose evidence is not available.
    pub(super) fn partial(&self) -> Vec<String> {
        MeasureTool::all_tools()
            .iter()
            .map(MeasureTool::name)
            .filter(|tool| {
                self.status
                    .get(tool)
                    .is_none_or(|state| state.status != InputStatus::Available)
            })
            .collect()
    }

    /// Tools whose evidence no longer matches the inputs.
    pub(super) fn stale(&self) -> Vec<&str> {
        self.status
            .iter()
            .filter(|(_, state)| state.status == InputStatus::Stale)
            .map(|(name, _)| name.as_str())
            .collect()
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
        if crate::findings::api::artifact(rule).is_some() {
            return evidence.api_rule_unavailability(rule);
        }
        let tool = match rule_tool(config, rule) {
            Ok(tool) => tool,
            Err(reason) => return Some(reason.into()),
        };
        let state = &self.status[&tool];
        if state.status != InputStatus::Available {
            return Some(format!("{tool}: {:?}", state.status));
        }
        rule_evidence_gap(rule, &tool, evidence)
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
            FailPolicy::Threshold
                if evidence
                    .rows::<crate::schema::MapNode>("map")
                    .is_ok_and(|nodes| nodes.iter().any(|node| node.total_score.is_none())) =>
            {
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
        FailPolicy::Adoption => Vec::new(),
        FailPolicy::Limits => vec!["hotspots".into(), "clones".into(), "locality".into()],
    }
}

/// The tool whose evidence evaluates `rule`, per the blocking-rule contract
/// (or the configured architecture rules).
fn rule_tool(config: &LensConfig, rule: &str) -> Result<String, &'static str> {
    let contracts =
        serde_json::from_str::<Value>(include_str!("../../contracts/blocking-rules.json"))
            .map_err(|_| "The blocking-rule contract inventory is malformed")?;
    let architecture = config
        .architecture
        .rules
        .iter()
        .find(|entry| entry.id == rule);
    if architecture.is_some_and(|entry| {
        entry.level == PolicyRuleLevel::Off || contracts["rules"].get(rule).is_some()
    }) {
        return Err("The architecture check is disabled or its ID collides with a native rule");
    }
    let family = contracts["rules"][rule]
        .as_str()
        .or_else(|| architecture.map(|_| "architecture"));
    let tool = family
        .and_then(|name| contracts["families"][name]["artifact"].as_str())
        .and_then(tool_for_file)
        .ok_or(
            "No supported per-rule evaluation coverage; finding absence is not a negative result",
        )?;
    Ok(if tool == "practices" {
        MeasureTool::for_practice_rule(rule).name()
    } else {
        tool
    })
}

/// Rule-specific evidence beyond the tool being current: required owners
/// need a reviewed policy; practice rules need their check to have executed.
fn rule_evidence_gap(rule: &str, tool: &str, evidence: &Evidence) -> Option<String> {
    if rule == crate::testing_policy::REQUIRED_OWNER_RULE {
        let reviews = evidence
            .rows::<crate::schema::TestingPolicyReview>("test-quality")
            .unwrap_or_default();
        let behaviors = evidence
            .rows::<crate::schema::BehaviorReview>("test-quality")
            .unwrap_or_default();
        return crate::testing_policy::required_owner_unavailability(reviews.first(), &behaviors);
    }
    if !tool.starts_with("practices") {
        return None;
    }
    let checks = evidence.checks().unwrap_or_default();
    let mut matching = checks
        .iter()
        .filter(|check| check.rule_id == rule)
        .peekable();
    let executed = matching.peek().is_some() && matching.all(|check| check.executed());
    (!executed).then(|| {
        "The practice check is absent, disabled, unavailable or has an unknown execution status"
            .into()
    })
}
