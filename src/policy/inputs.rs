use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::FailPolicy;
use crate::config::{ArchitectureConfig, PolicyRuleLevel};
use crate::evidence::Evidence;
use crate::evidence::{InputState, InputStatus};
use crate::tool::MeasureTool;

/// Evidence collected by commands other than `measure`.
const SIDE_TOOLS: [&str; 3] = ["performance", "repository-outcomes", "operational-evidence"];

#[derive(Default)]
pub(super) struct Inputs {
    /// Availability keyed by tool name.
    pub(super) status: BTreeMap<String, InputState>,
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
        if let Some(reason) = crate::telemetry::expired(evidence) {
            inputs.status.insert(
                "operational-evidence".into(),
                InputState::new(InputStatus::Stale, Some(reason)),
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
        architecture: &ArchitectureConfig,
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
        if architecture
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
        architecture: &ArchitectureConfig,
        rule: &str,
        evidence: &Evidence,
    ) -> Option<String> {
        if crate::findings::api::tool(rule).is_some() {
            return evidence.api_rule_unavailability(rule);
        }
        let tool = match rule_tool(architecture, rule) {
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
fn rule_tool(architecture: &ArchitectureConfig, rule: &str) -> Result<String, &'static str> {
    let contracts =
        serde_json::from_str::<Value>(include_str!("../../contracts/blocking-rules.json"))
            .map_err(|_| "The blocking-rule contract inventory is malformed")?;
    let architecture = architecture.rules.iter().find(|entry| entry.id == rule);
    if architecture.is_some_and(|entry| {
        entry.level == PolicyRuleLevel::Off || contracts["rules"].get(rule).is_some()
    }) {
        return Err("The architecture check is disabled or its ID collides with a native rule");
    }
    let family = contracts["rules"][rule]
        .as_str()
        .or_else(|| architecture.map(|_| "architecture"));
    let tool = family
        .and_then(|name| contracts["families"][name]["tool"].as_str())
        .filter(|tool| {
            MeasureTool::schema_tools()
                .iter()
                .any(|known| known.name() == *tool)
        })
        .map(str::to_string)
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
        return crate::testing_policy::required_owner_unavailability(evidence);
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

/// Why `--fail-on test-failure` fails: the latest correctness run failed,
/// or none was measured.
pub(super) fn test_failures(evidence: &Evidence) -> Vec<Value> {
    let Some(run) = evidence
        .rows::<crate::schema::TestRun>("correctness-run")
        .ok()
        .and_then(|mut rows| rows.pop())
    else {
        return vec![json!({"reason": "correctness-run has not been measured"})];
    };
    if run.failed > 0 || run.run_failed || run.compile_failed {
        vec![json!({
            "failed_tests": run.failed,
            "run_failed": run.run_failed,
            "compile_failed": run.compile_failed,
        })]
    } else {
        Vec::new()
    }
}

/// Map modules whose total score exceeds `maximum` (`--fail-on threshold`).
pub(super) fn threshold_violations(evidence: &Evidence, maximum: f64) -> Result<Vec<Value>> {
    Ok(evidence
        .rows::<crate::schema::MapNode>("map")?
        .iter()
        .filter_map(|node| {
            let score = node.total_score?;
            (score > maximum)
                .then(|| json!({"module": node.id, "score": score, "maximum": maximum}))
        })
        .collect())
}
