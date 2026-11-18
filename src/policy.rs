use anyhow::{Result, bail};
use clap::ValueEnum;
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::contracts::InputStatus;
use crate::evidence::Evidence;
use crate::schema::Finding;
use crate::tool::MeasureTool;

#[cfg(test)]
#[path = "policy/tests.rs"]
mod input_tests;
mod inputs;

#[derive(Clone, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum FailPolicy {
    Partial,
    TestFailure,
    PracticeFailure,
    ReliabilityFinding,
    OperationalFailure,
    Threshold,
}

pub(crate) fn run_check(
    config: &LensConfig,
    fail_on: &[FailPolicy],
    max_total_score: f64,
) -> Result<()> {
    let report = evaluate(config, fail_on, max_total_score)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report["passed"] == false {
        bail!("quality policy failed: {}", report["failed_policies"]);
    }
    Ok(())
}

/// Evaluates policy against current evidence and stores the outcome rows.
pub(crate) fn evaluate(
    config: &LensConfig,
    fail_on: &[FailPolicy],
    max_total_score: f64,
) -> Result<Value> {
    let evidence = Evidence::load(config)?;
    let inputs = inputs::Inputs::load(config, &evidence);
    let mut input_failures = inputs.failures(config, fail_on);
    let stale_artifacts = inputs
        .status
        .iter()
        .filter(|(_, state)| state.status == InputStatus::Stale)
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let documents = &inputs.documents;
    let partial_artifacts = partial_artifacts(&inputs);
    let test_failures = test_failures(documents);
    let classify_tool = |tool| -> Result<FindingClassification> {
        Ok(classify_findings(config, evidence.findings(tool)?))
    };
    let practices = classify_tool("practices")?;
    let api = classify_tool("api-health")?;
    let reliability = classify_tool("reliability")?;
    let architecture = classify_tool("architecture-rules")?;
    let test_quality = classify_tool("test-quality")?;
    let operational_failures = operational_failures(documents);
    let external_evidence = crate::external::current_findings(config);
    let external = classify_findings(
        config,
        external_evidence
            .findings
            .iter()
            .map(Finding::from_value)
            .collect(),
    );
    let design_review = crate::design_review::evaluate(config);
    let design_findings = classify_findings(
        config,
        design_review
            .findings
            .iter()
            .map(Finding::from_value)
            .collect(),
    );
    input_failures.extend(external_input_failures(config, &external_evidence.reasons));
    let classified = [
        &practices,
        &api,
        &reliability,
        &architecture,
        &test_quality,
        &external,
        &design_findings,
    ];
    let policy_rule_evaluations = evaluate_policy_rules(
        &config.policy,
        classified.iter().flat_map(|group| group.active.iter()),
        |rule| {
            if rule == crate::design_review::RULE {
                design_review.unavailable.clone()
            } else {
                inputs.rule_unavailability(config, rule, &evidence)
            }
        },
    );
    let policy_rule_violations = policy_rule_evaluations
        .iter()
        .filter(|evaluation| evaluation["status"] == "exceeded")
        .cloned()
        .collect::<Vec<_>>();
    let policy_rule_errors = policy_rule_evaluations
        .iter()
        .filter(|evaluation| {
            ["exceeded", "incomplete"].contains(&evaluation["status"].as_str().unwrap_or_default())
        })
        .filter(|evaluation| evaluation["level"] == "error")
        .count();
    let waived_findings = classified
        .iter()
        .flat_map(|group| &group.waived)
        .collect::<Vec<_>>();
    let expired_waivers = config.policy.expired_waivers();
    let current_map = documents.get("map.json").map(artifact_payload);
    let threshold_violations = current_map
        .map(|map| threshold_violations(map, max_total_score))
        .unwrap_or_default();

    let policy_evidence = PolicyEvidence {
        partial_artifacts: &partial_artifacts,
        test_failures: &test_failures,
        practice_failures: &practices.errors,
        reliability_findings: &reliability.errors,
        operational_failures: &operational_failures,
        threshold_violations: &threshold_violations,
    };
    let mut failed_policies = failed_cli_policies(fail_on, &policy_evidence);
    failed_policies.extend(
        input_failures
            .iter()
            .filter_map(|failure| failure["policy"].as_str())
            .map(str::to_string),
    );
    if policy_rule_errors > 0 {
        failed_policies.push("configured-rules".to_string());
    }
    if !architecture.errors.is_empty() {
        failed_policies.push("architecture-rules".to_string());
    }
    let enabled_policies = enabled_policies(config, fail_on);
    failed_policies.sort();
    failed_policies.dedup();
    let view = |findings: &[Finding]| -> Vec<Value> {
        findings
            .iter()
            .map(|finding| finding.report(config))
            .collect()
    };
    let api_findings = api
        .active
        .iter()
        .chain(
            practices
                .active
                .iter()
                .filter(|finding| crate::findings::api::artifact(&finding.rule_id).is_some()),
        )
        .cloned()
        .collect::<Vec<_>>();
    let report = json!({
        "version": 3,
        "generated_from": "rqlens",
        "passed": failed_policies.is_empty(),
        "enabled_policies": enabled_policies,
        "failed_policies": failed_policies,
        "partial_artifacts": partial_artifacts,
        "stale_artifacts": stale_artifacts,
        "artifact_status": inputs.status,
        "input_failures": input_failures,
        "test_failures": test_failures,
        "api_findings": view(&api_findings),
        "api_rule_coverage": crate::findings::api::coverage_view(config, documents),
        "design_review": design_review.evidence,
        "design_review_findings": view(&design_findings.active),
        "practice_checks": evidence.checks()?,
        "practice_failures": view(&practices.errors),
        "practice_warnings": view(&practices.warnings),
        "reliability_findings": view(&reliability.errors),
        "reliability_warnings": view(&reliability.warnings),
        "architecture_violations": view(&architecture.errors),
        "architecture_warnings": view(&architecture.warnings),
        "test_quality_findings": view(&test_quality.errors),
        "test_quality_warnings": view(&test_quality.warnings),
        "reliability_out_of_scope": view(&reliability.out_of_scope),
        "operational_failures": operational_failures,
        "external_findings": view(&external.active),
        "external_evidence_reasons": external_evidence.reasons,
        "external_evidence": external_evidence.documents,
        "waived_findings": waived_findings,
        "expired_waivers": expired_waivers,
        "policy_rule_evaluations": policy_rule_evaluations,
        "policy_rule_violations": policy_rule_violations,
        "threshold_violations": threshold_violations,
        "limits": {"max_total_score": max_total_score},
    });
    store_outcome(config, &report)?;
    Ok(report)
}

fn store_outcome(config: &LensConfig, report: &Value) -> Result<()> {
    let text = |value: &Value| value.as_str().map(str::to_string);
    let join = |value: &Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(",")
    };
    let outcome = crate::schema::PolicyOutcome {
        passed: report["passed"] == true,
        enabled_policies: join(&report["enabled_policies"]),
        failed_policies: join(&report["failed_policies"]),
        max_total_score: report["limits"]["max_total_score"]
            .as_f64()
            .unwrap_or_default(),
    };
    let rules = report["policy_rule_evaluations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|rule| crate::schema::PolicyRule {
            rule_id: text(&rule["rule_id"]).unwrap_or_default(),
            level: text(&rule["level"]).unwrap_or_default(),
            maximum: rule["maximum"].as_i64().unwrap_or_default(),
            counting_unit: text(&rule["counting_unit"]),
            observed: rule["observed"].as_i64(),
            excluded: rule["excluded"].as_i64().unwrap_or_default(),
            status: text(&rule["status"]).unwrap_or_default(),
            reason: text(&rule["reason"]),
        })
        .collect::<Vec<_>>();
    let failures = report["input_failures"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|failure| crate::schema::PolicyInputFailure {
            policy: text(&failure["policy"]).unwrap_or_default(),
            artifact: text(&failure["artifact"]),
            status: text(&failure["status"]).unwrap_or_default(),
            reason: text(&failure["reason"]),
        })
        .collect::<Vec<_>>();
    crate::store::Store::open(&config.output_dir)?.transaction(|transaction| {
        transaction.clear("check")?;
        transaction.insert("check", &[outcome])?;
        transaction.insert("check", &rules)?;
        transaction.insert("check", &failures)
    })
}

fn external_input_failures(config: &LensConfig, reasons: &[String]) -> Vec<Value> {
    if config.policy.external_adapters().next().is_none() {
        return Vec::new();
    }
    reasons.iter().map(|reason| json!({"policy": "external-evidence", "status": "incomplete", "reason": reason})).collect()
}

fn enabled_policies(config: &LensConfig, fail_on: &[FailPolicy]) -> Vec<String> {
    let mut policies = fail_on
        .iter()
        .map(|policy| policy.as_str().to_string())
        .collect::<Vec<_>>();
    if !config.policy.rules.is_empty() {
        policies.push("configured-rules".to_string());
    }
    if !config.architecture.rules.is_empty() {
        policies.push("architecture-rules".to_string());
    }
    policies
}

struct PolicyEvidence<'a> {
    partial_artifacts: &'a [String],
    test_failures: &'a [Value],
    practice_failures: &'a [Finding],
    reliability_findings: &'a [Finding],
    operational_failures: &'a [Value],
    threshold_violations: &'a [Value],
}

fn failed_cli_policies(fail_on: &[FailPolicy], evidence: &PolicyEvidence<'_>) -> Vec<String> {
    fail_on
        .iter()
        .filter(|policy| match policy {
            FailPolicy::Partial => !evidence.partial_artifacts.is_empty(),
            FailPolicy::TestFailure => !evidence.test_failures.is_empty(),
            FailPolicy::PracticeFailure => !evidence.practice_failures.is_empty(),
            FailPolicy::ReliabilityFinding => !evidence.reliability_findings.is_empty(),
            FailPolicy::OperationalFailure => !evidence.operational_failures.is_empty(),
            FailPolicy::Threshold => !evidence.threshold_violations.is_empty(),
        })
        .map(|policy| policy.as_str().to_string())
        .collect()
}

impl FailPolicy {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Partial => "partial",
            Self::TestFailure => "test-failure",
            Self::PracticeFailure => "practice-failure",
            Self::ReliabilityFinding => "reliability-finding",
            Self::OperationalFailure => "operational-failure",
            Self::Threshold => "threshold",
        }
    }
}

fn partial_artifacts(inputs: &inputs::Inputs) -> Vec<String> {
    MeasureTool::all_tools()
        .iter()
        .map(MeasureTool::name)
        .filter(|tool| {
            inputs
                .status
                .get(tool)
                .is_none_or(|state| state.status != InputStatus::Available)
        })
        .collect()
}

fn test_failures(documents: &std::collections::BTreeMap<String, Value>) -> Vec<Value> {
    let Some(document) = documents.get("correctness_review.json") else {
        return vec![json!({"reason": "correctness_review.json is missing"})];
    };
    let data = artifact_payload(document);
    let failed = data["summary"]["failed"].as_u64().unwrap_or(0);
    let run_failed = data["summary"]["run_failed"].as_bool().unwrap_or(false);
    if failed > 0 || run_failed || data["summary"]["compile_failed"] == true {
        vec![json!({
            "failed_tests": failed,
            "run_failed": run_failed,
            "compile_failed": data["summary"]["compile_failed"].as_bool().unwrap_or(false),
        })]
    } else {
        Vec::new()
    }
}

fn operational_failures(documents: &std::collections::BTreeMap<String, Value>) -> Vec<Value> {
    documents
        .get("operational_evidence.json")
        .map(artifact_payload)
        .and_then(|data| data["records"].as_array())
        .into_iter()
        .flatten()
        .filter(|record| record["status"] == "breached")
        .cloned()
        .collect()
}

struct FindingClassification {
    active: Vec<Finding>,
    errors: Vec<Finding>,
    warnings: Vec<Finding>,
    waived: Vec<Value>,
    out_of_scope: Vec<Finding>,
}

fn classify_findings(config: &LensConfig, findings: Vec<Finding>) -> FindingClassification {
    let (active, waived) = apply_waivers(config, findings);
    let (active, out_of_scope): (Vec<_>, Vec<_>) = active
        .into_iter()
        .partition(|finding| finding.policy_selected);
    let (errors, warnings) = active
        .iter()
        .cloned()
        .partition(|finding| finding.level() == "error");
    FindingClassification {
        active,
        errors,
        warnings,
        waived,
        out_of_scope,
    }
}

fn apply_waivers(config: &LensConfig, findings: Vec<Finding>) -> (Vec<Finding>, Vec<Value>) {
    let mut active = Vec::new();
    let mut waived = Vec::new();
    for finding in findings {
        if let Some(waiver) = finding.active_waiver(config) {
            waived.push(json!({"finding": finding.report(config), "waiver": waiver}));
        } else {
            active.push(finding);
        }
    }
    (active, waived)
}

fn evaluate_policy_rules<'a>(
    policy: &crate::config::PolicyConfig,
    findings: impl Iterator<Item = &'a Finding> + Clone,
    unavailability: impl Fn(&str) -> Option<String>,
) -> Vec<Value> {
    policy
        .rules
        .iter()
        .map(|(rule_id, rule)| {
            let matching = findings
                .clone()
                .filter(|finding| &finding.rule_id == rule_id)
                .collect::<Vec<_>>();
            let observed = matching
                .iter()
                .filter(|finding| {
                    rule.includes(finding.path.as_deref(), finding.package_name.as_deref())
                })
                .count();
            let excluded = matching.len().saturating_sub(observed);
            let disabled = rule.level == crate::config::PolicyRuleLevel::Off;
            let reason = if disabled {
                None
            } else {
                unavailability(rule_id)
            };
            let complete = !disabled && reason.is_none();
            json!({
                "rule_id": rule_id,
                "level": rule.level.as_str(),
                "maximum": rule.max,
                "counting_unit": crate::findings::counting_unit(rule_id),
                "observed": complete.then_some(observed),
                "observed_findings": observed,
                "excess": complete.then_some(observed.saturating_sub(rule.max)),
                "excluded": excluded,
                "evaluation_complete": complete,
                "reason": reason,
                "status": if disabled {
                    "disabled"
                } else if !complete {
                    "incomplete"
                } else if observed > rule.max {
                    "exceeded"
                } else {
                    "passed"
                },
            })
        })
        .collect()
}

fn threshold_violations(map: &Value, maximum: f64) -> Vec<Value> {
    map["graph"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let data = &node["data"];
            let score = data["total_score"].as_f64()?;
            (score > maximum)
                .then(|| json!({"module": data["id"], "score": score, "maximum": maximum}))
        })
        .collect()
}

fn artifact_payload(value: &Value) -> &Value {
    value
        .get("data")
        .or_else(|| value.get("records"))
        .unwrap_or(value)
}
