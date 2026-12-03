use anyhow::{Result, bail};
use clap::ValueEnum;
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::evidence::Evidence;
use crate::schema::Finding;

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
    /// Applicable capabilities are in use (or declined with a reason) and slow
    /// checks are recent enough.
    Adoption,
    /// Measurements stay within the strong metric limits (`[limits]` and the
    /// rqlens standard).
    Limits,
}

pub(crate) fn run_check(
    config: &LensConfig,
    fail_on: &[FailPolicy],
    max_total_score: f64,
) -> Result<()> {
    let report = evaluate(config, fail_on, max_total_score)?;
    for warning in report["limit_warnings"].as_array().into_iter().flatten() {
        eprintln!("{}", warning.as_str().unwrap_or_default());
    }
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
    let inputs = inputs::Inputs::load(&evidence);
    let external_evidence = crate::external::current_findings(config, &evidence);
    let design_review = crate::design_review::evaluate(config);
    let groups = Groups::classify(config, &evidence, &external_evidence, &design_review)?;
    let adoption = crate::adoption::evaluate(config, &evidence);
    let limits = crate::limits::evaluate(config, &evidence);
    let mut input_failures = inputs.failures(config, fail_on, &evidence);
    input_failures.extend(external_input_failures(config, &external_evidence.reasons));
    if fail_on.contains(&FailPolicy::Adoption) {
        input_failures.extend(crate::adoption::failures(&adoption));
    }
    let policy_rule_evaluations = evaluate_policy_rules(&config.policy, groups.active(), |rule| {
        if rule == crate::design_review::RULE {
            design_review.unavailable.clone()
        } else {
            inputs.rule_unavailability(config, rule, &evidence)
        }
    });
    let partial_artifacts = inputs.partial();
    let test_failures = test_failures(&evidence);
    let operational_failures = operational_failures(&evidence);
    let map_nodes = evidence.rows::<crate::schema::MapNode>("map")?;
    let threshold_violations = threshold_violations(&map_nodes, max_total_score);
    let failed_policies = failed_policies(
        fail_on,
        &PolicyEvidence {
            partial_artifacts: &partial_artifacts,
            test_failures: &test_failures,
            practice_failures: &groups.practices.errors,
            reliability_findings: &groups.reliability.errors,
            operational_failures: &operational_failures,
            threshold_violations: &threshold_violations,
            limits_failed: limits.failed(),
        },
        &input_failures,
        &policy_rule_evaluations,
        &groups.architecture.errors,
    );
    let mut report = json!({
        "version": 3,
        "generated_from": "rqlens",
        "passed": failed_policies.is_empty(),
        "enabled_policies": enabled_policies(config, fail_on),
        "failed_policies": failed_policies,
        "partial_artifacts": partial_artifacts,
        "stale_artifacts": inputs.stale(),
        "artifact_status": inputs.status,
        "input_failures": input_failures,
        "test_failures": test_failures,
        "api_rule_coverage": evidence.api_rule_coverage(),
        "design_review": design_review.evidence,
        "practice_checks": evidence.checks()?,
        "adoption": adoption,
        "operational_failures": operational_failures,
        "external_evidence_reasons": external_evidence.reasons,
        "external_evidence": external_evidence.documents,
        "expired_waivers": config.policy.expired_waivers(),
        "policy_rule_violations": policy_rule_evaluations
            .iter()
            .filter(|evaluation| evaluation["status"] == "exceeded")
            .collect::<Vec<_>>(),
        "policy_rule_evaluations": policy_rule_evaluations,
        "threshold_violations": threshold_violations,
        "limits": {"max_total_score": max_total_score},
        "limit_warnings": limits.warnings(),
        "metric_limits": limits,
    });
    if let (Some(report), Value::Object(findings)) = (report.as_object_mut(), groups.report(config))
    {
        report.extend(findings);
    }
    store_outcome(config, &report)?;
    Ok(report)
}

/// The findings `check` judges, classified per producer.
struct Groups {
    practices: FindingClassification,
    api: FindingClassification,
    reliability: FindingClassification,
    architecture: FindingClassification,
    test_quality: FindingClassification,
    external: FindingClassification,
    design: FindingClassification,
}

impl Groups {
    fn classify(
        config: &LensConfig,
        evidence: &Evidence,
        external: &crate::external::ExternalEvidence,
        design_review: &crate::design_review::Projection,
    ) -> Result<Self> {
        let tool = |tool| -> Result<FindingClassification> {
            Ok(classify_findings(config, evidence.findings(tool)?))
        };
        Ok(Self {
            practices: tool("practices")?,
            api: tool("api-health")?,
            reliability: tool("reliability")?,
            architecture: tool("architecture-rules")?,
            test_quality: tool("test-quality")?,
            external: classify_findings(config, external.findings.clone()),
            design: classify_findings(
                config,
                design_review
                    .findings
                    .iter()
                    .map(Finding::from_value)
                    .collect(),
            ),
        })
    }

    fn all(&self) -> [&FindingClassification; 7] {
        [
            &self.practices,
            &self.api,
            &self.reliability,
            &self.architecture,
            &self.test_quality,
            &self.external,
            &self.design,
        ]
    }

    /// Findings configured rules count.
    fn active(&self) -> impl Iterator<Item = &Finding> + Clone {
        self.all().into_iter().flat_map(|group| group.active.iter())
    }

    /// The report's finding sections.
    fn report(&self, config: &LensConfig) -> Value {
        let view = |findings: &[Finding]| -> Vec<Value> {
            findings
                .iter()
                .map(|finding| finding.report(config))
                .collect()
        };
        // Practice findings with an API rule also count as API findings.
        let api_findings =
            self.api
                .active
                .iter()
                .chain(
                    self.practices.active.iter().filter(|finding| {
                        crate::findings::api::artifact(&finding.rule_id).is_some()
                    }),
                )
                .cloned()
                .collect::<Vec<_>>();
        json!({
            "api_findings": view(&api_findings),
            "design_review_findings": view(&self.design.active),
            "practice_failures": view(&self.practices.errors),
            "practice_warnings": view(&self.practices.warnings),
            "reliability_findings": view(&self.reliability.errors),
            "reliability_warnings": view(&self.reliability.warnings),
            "architecture_violations": view(&self.architecture.errors),
            "architecture_warnings": view(&self.architecture.warnings),
            "test_quality_findings": view(&self.test_quality.errors),
            "test_quality_warnings": view(&self.test_quality.warnings),
            "reliability_out_of_scope": view(&self.reliability.out_of_scope),
            "external_findings": view(&self.external.active),
            "waived_findings": self.all().iter().flat_map(|group| &group.waived).collect::<Vec<_>>(),
        })
    }
}

/// Every policy that failed: requested ones, input failures, configured
/// rules at error level and architecture rules.
fn failed_policies(
    fail_on: &[FailPolicy],
    evidence: &PolicyEvidence<'_>,
    input_failures: &[Value],
    rule_evaluations: &[Value],
    architecture_errors: &[Finding],
) -> Vec<String> {
    let rule_errors = rule_evaluations.iter().any(|evaluation| {
        evaluation["level"] == "error"
            && matches!(
                evaluation["status"].as_str(),
                Some("exceeded" | "incomplete")
            )
    });
    let mut failed = failed_cli_policies(fail_on, evidence);
    failed.extend(
        input_failures
            .iter()
            .filter_map(|failure| failure["policy"].as_str())
            .map(str::to_string),
    );
    if rule_errors {
        failed.push("configured-rules".to_string());
    }
    if !architecture_errors.is_empty() {
        failed.push("architecture-rules".to_string());
    }
    failed.sort();
    failed.dedup();
    failed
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
        transaction.insert("check", std::slice::from_ref(&outcome))?;
        transaction.insert("check", &rules)?;
        transaction.insert("check", &failures)
    })?;
    crate::runs::policy_outcome(config, &outcome, &rules);
    Ok(())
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
    limits_failed: bool,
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
            FailPolicy::Limits => evidence.limits_failed,
            // Reported through input failures, one per capability.
            FailPolicy::Adoption => false,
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
            Self::Adoption => "adoption",
            Self::Limits => "limits",
        }
    }
}

fn test_failures(evidence: &Evidence) -> Vec<Value> {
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

fn operational_failures(evidence: &Evidence) -> Vec<Value> {
    evidence
        .rows::<crate::schema::OperationalSignal>("operational-evidence")
        .unwrap_or_default()
        .into_iter()
        .filter(|signal| signal.status == "breached")
        .filter_map(|signal| serde_json::to_value(signal).ok())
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

fn threshold_violations(nodes: &[crate::schema::MapNode], maximum: f64) -> Vec<Value> {
    nodes
        .iter()
        .filter_map(|node| {
            let score = node.total_score?;
            (score > maximum)
                .then(|| json!({"module": node.id, "score": score, "maximum": maximum}))
        })
        .collect()
}
