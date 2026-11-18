//! Typed finding and practice-check rows, and their policy semantics.
use crate::config::{LensConfig, PolicyWaiver};
use crate::measurement::Rows;
use crate::schema::{
    ApiCoverageFile, ApiDocumentation, ApiRuleCoverage, Finding, LintOverride, LintSelected,
    LintSelection, PracticeCheck, PracticeMetric, PracticeSummary,
};
use serde_json::{Map, Value, json};

/// Fields promoted to typed columns; everything else becomes display detail.
const COLUMNS: &[&str] = &[
    "id",
    "identity_version",
    "rule_id",
    "message",
    "title",
    "severity",
    "disposition",
    "status",
    "category",
    "kind",
    "scope",
    "path",
    "line",
    "column",
    "package_name",
    "target_name",
    "module_key",
    "source",
    "counting_unit",
    "code",
    "policy_selected",
    // Bulky or derived envelopes are not finding detail.
    "measurement_confidence",
    "origin",
    "policy_scope",
    "module_id",
    "identity_backend",
];

impl Finding {
    /// SARIF level: policy disposition wins over native severity.
    pub(crate) fn level(&self) -> &'static str {
        match self.disposition.as_deref() {
            Some("block") => "error",
            Some("warn") => "warning",
            Some("review" | "info") => "note",
            _ => match self.severity.as_str() {
                "error" => "error",
                "warning" => "warning",
                _ => "note",
            },
        }
    }

    /// Unavailable or failed executions are evidence gaps and cannot be waived.
    pub(crate) fn waivable(&self) -> bool {
        !matches!(
            self.status.as_deref(),
            Some("unavailable" | "timed-out" | "failed_execution" | "incomplete")
        )
    }

    pub(crate) fn active_waiver<'a>(&self, config: &'a LensConfig) -> Option<&'a PolicyWaiver> {
        config
            .policy
            .active_waiver(&self.rule_id, self.path.as_deref())
            .filter(|_| self.waivable())
    }

    /// Rule-specific detail, parsed for display.
    pub(crate) fn detail_value(&self) -> Value {
        self.detail
            .as_deref()
            .and_then(|detail| serde_json::from_str(detail).ok())
            .unwrap_or(Value::Null)
    }

    /// Report view: typed columns, rule-specific detail flattened beside them,
    /// and the live policy scope.
    pub(crate) fn report(&self, config: &LensConfig) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.remove("detail");
            if let Value::Object(detail) = self.detail_value() {
                for (key, field) in detail {
                    object.entry(key).or_insert(field);
                }
            }
        }
        value["policy_scope"] = config.policy.rules.get(&self.rule_id).map_or(Value::Null, |rule| {
            json!({"included": rule.includes(self.path.as_deref(), self.package_name.as_deref()), "configuration": rule})
        });
        value
    }

    /// Builds a row from a producer's finding object.
    pub(crate) fn from_value(value: &Value) -> Self {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        let integer = |key: &str| value[key].as_i64();
        let detail = value
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter(|(key, _)| !COLUMNS.contains(&key.as_str()))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<Map<_, _>>()
            })
            .filter(|detail| !detail.is_empty())
            .map(|detail| Value::Object(detail).to_string());
        let rule_id = text("rule_id").unwrap_or_default();
        Self {
            id: text("id").unwrap_or_default(),
            identity_version: text("identity_version").unwrap_or_else(|| "source-anchor-v1".into()),
            message: text("message")
                .or_else(|| text("title"))
                .unwrap_or_else(|| rule_id.clone()),
            rule_id,
            severity: text("severity").unwrap_or_else(|| "note".into()),
            disposition: text("disposition"),
            status: text("status"),
            category: text("category"),
            kind: text("kind"),
            scope: text("scope"),
            path: text("path").filter(|path| !path.is_empty()),
            line: integer("line"),
            column: integer("column"),
            package_name: text("package_name"),
            target_name: text("target_name"),
            module_key: text("module_key"),
            help_uri: text("source"),
            counting_unit: text("counting_unit")
                .or_else(|| text("rule_id").as_deref().and_then(super::counting_unit)),
            code: text("code"),
            policy_selected: value["policy_selected"] != false,
            detail,
        }
    }
}

impl PracticeCheck {
    pub(crate) fn from_value(check: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_string);
        let evidence = &check["evidence"];
        Self {
            rule_id: text(&check["rule_id"]).unwrap_or_default(),
            title: text(&check["title"]).unwrap_or_default(),
            status: text(&check["status"]).unwrap_or_else(|| "unknown".into()),
            severity: text(&check["severity"]).unwrap_or_else(|| "note".into()),
            category: text(&check["category"]).unwrap_or_default(),
            help_uri: text(&check["source"]),
            tool_name: text(&check["tool"]),
            tool_version: text(&check["tool_version"]),
            command: evidence["command"].as_array().map(|command| {
                command
                    .iter()
                    .map(|part| part.as_str().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(" ")
            }),
            exit_code: evidence["exit_code"].as_i64(),
            duration_ms: evidence["duration_ms"].as_i64(),
            reason: text(&evidence["reason"]).or_else(|| text(&check["reason"])),
            lint_profile: lint_identity(&check["lint_profile"]["identity"]),
        }
    }

    /// Whether the check actually executed with a definite outcome.
    pub(crate) fn executed(&self) -> bool {
        matches!(self.status.as_str(), "passed" | "failed")
    }
}

/// Legacy documents projected entirely into rows; no JSON file is written.
pub(crate) const PROJECTED_FILES: [&str; 6] = [
    "semantic_api.json",
    "source_expansion.json",
    "api_health.json",
    "rust_practices.json",
    "test_quality.json",
    "balance_risk.json",
];

/// Typed rows for a document produced by a not-yet-typed producer: its
/// findings, and for practices and API health the full evidence.
pub(crate) fn projected_rows(config: &LensConfig, file: &str, document: &Value) -> Rows {
    let mut rows = Rows::default();
    match file {
        "rust_practices.json" => {
            let projection = super::practices::project(config, Some(document));
            let checks = document["data"]["checks"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            rows.add(
                projection
                    .findings
                    .iter()
                    .map(Finding::from_value)
                    .collect::<Vec<_>>(),
            )
            .add(
                checks
                    .iter()
                    .map(PracticeCheck::from_value)
                    .collect::<Vec<_>>(),
            )
            .add(checks.iter().flat_map(practice_metrics).collect::<Vec<_>>())
            .add(vec![practice_summary(&document["data"])])
            .add(rule_coverage(config, "rust_practices.json", document));
            lint_rows(&checks, &mut rows);
        }
        "api_health.json" => {
            rows.add(source_findings(config, file, document))
                .add(
                    document["records"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(api_documentation)
                        .collect::<Vec<_>>(),
                )
                .add(rule_coverage(config, "api_health.json", document))
                .add(
                    document["api_policy_coverage"]["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(api_coverage_file)
                        .collect::<Vec<_>>(),
                );
        }
        "semantic_api.json" => {
            crate::producers::semantic_api::rows::add(&document["data"], &mut rows);
        }
        "source_expansion.json" => {
            crate::semantic::expansion::rows::add(&document["data"], &mut rows);
        }
        "balance_risk.json" => {
            rows.add(source_findings(config, file, document));
            crate::balance_risk::rows::add(&document["data"], &mut rows);
        }
        "test_quality.json" => {
            rows.add(source_findings(config, file, document));
            crate::testing_policy::rows::add(&document["data"], &mut rows);
        }
        _ if super::SOURCE_FILES.iter().any(|(name, _)| *name == file) => {
            rows.add(source_findings(config, file, document));
        }
        _ => {}
    }
    rows
}

fn source_findings(config: &LensConfig, file: &str, document: &Value) -> Vec<Finding> {
    super::source(config, file, Some(document))
        .iter()
        .map(Finding::from_value)
        .collect()
}

/// Evaluation coverage of the API rules whose evidence `file` carries.
fn rule_coverage(config: &LensConfig, file: &str, document: &Value) -> Vec<ApiRuleCoverage> {
    let registry = super::api::contracts();
    std::iter::once(super::api::DOCS_RULE)
        .chain(
            registry["profile_rules"]
                .as_object()
                .into_iter()
                .flat_map(|rules| rules.keys().map(String::as_str)),
        )
        .filter(|rule| super::api::artifact(rule) == Some(file))
        .map(|rule| {
            let reason = super::api::unavailability(config, rule, document);
            ApiRuleCoverage {
                rule_id: rule.into(),
                counting_unit: super::api::counting_unit(rule),
                evaluation_complete: reason.is_none(),
                reason,
            }
        })
        .collect()
}

fn api_coverage_file(file: &Value) -> ApiCoverageFile {
    let text = |key: &str| file[key].as_str().unwrap_or_default().to_string();
    ApiCoverageFile {
        path: text("path"),
        package_name: text("package_name"),
        target_name: text("target_name"),
        status: text("status"),
        reason: file["reason"].as_str().map(str::to_string),
        test_scope: file["test_scope"] == true,
        hidden_ancestry: file["hidden_ancestry"] == true,
        ambiguous_mount: file["ambiguous_mount"] == true,
        cargo_root_count: file["cargo_roots"].as_array().map_or(0, Vec::len),
        is_crate_root: file["is_crate_root"].as_bool(),
        public_item_count: file["public_item_count"].as_u64(),
        documented_public_item_count: file["documented_public_item_count"].as_u64(),
        missing_public_item_count: file["missing_public_item_count"].as_u64(),
        missing_crate_documentation: file["missing_crate_documentation"].as_bool(),
    }
}

fn api_documentation(record: &Value) -> ApiDocumentation {
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_string();
    let list = |key: &str, separator: &str| {
        record[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(separator)
    };
    ApiDocumentation {
        path: text("path"),
        module_key: text("module_key"),
        module_id: text("module_id"),
        package_name: text("package_name"),
        target_name: text("target_name"),
        is_crate_root: record["is_crate_root"].as_bool(),
        crate_level_documentation: record["crate_level_documentation"].as_bool(),
        public_item_count: record["public_item_count"].as_u64(),
        documented_public_item_count: record["documented_public_item_count"].as_u64(),
        missing_documentation_count: record["missing_documentation_count"].as_u64(),
        documentation_percent: record["documentation_percent"].as_f64(),
        observed_public_item_count: record["observed_public_item_count"].as_u64(),
        observed_documented_public_item_count: record["observed_documented_public_item_count"]
            .as_u64(),
        signals: list("signals", ","),
        limitations: list("documentation_limitations", "; "),
    }
}

/// Numeric leaves of a check's metrics, named by their dotted path.
fn practice_metrics(check: &Value) -> Vec<PracticeMetric> {
    fn walk(prefix: &str, value: &Value, rule: &str, output: &mut Vec<PracticeMetric>) {
        match value {
            Value::Object(object) => {
                for (key, child) in object {
                    if key == "measurement_confidence" {
                        continue;
                    }
                    let name = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    walk(&name, child, rule, output);
                }
            }
            Value::Number(number) => output.push(PracticeMetric {
                rule_id: rule.into(),
                name: prefix.into(),
                value: number.as_f64().unwrap_or_default(),
            }),
            _ => {}
        }
    }
    let mut output = Vec::new();
    let rule = check["rule_id"].as_str().unwrap_or_default();
    walk("", &check["metrics"]["summary"], rule, &mut output);
    output
}

fn practice_summary(data: &Value) -> PracticeSummary {
    let summary = &data["summary"];
    let count = |key: &str| summary[key].as_u64().unwrap_or_default();
    PracticeSummary {
        check_count: count("check_count"),
        diagnostic_count: count("diagnostic_count"),
        passed: count("passed"),
        failed_errors: count("failed_errors"),
        failed_warnings: count("failed_warnings"),
        unavailable: count("unavailable"),
        skipped: count("skipped"),
        conformant: summary["conformant"] == true,
        lint_profile: lint_identity(&data["lint_profile"]),
    }
}

/// `id@version` of a selected lint profile.
fn lint_identity(identity: &Value) -> Option<String> {
    Some(format!(
        "{}@{}",
        identity["id"].as_str()?,
        identity["version"].as_u64()?
    ))
}

/// Lint-profile selection, selected lints and authored overrides of the
/// Clippy profile checks in a practices document.
fn lint_rows(checks: &[Value], rows: &mut Rows) {
    let mut selections = Vec::new();
    let mut selected = Vec::new();
    let mut overrides = Vec::new();
    for check in checks {
        let selection = &check["lint_profile"];
        if lint_identity(&selection["identity"]).is_none() {
            continue;
        }
        let profile_id = selection["identity"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let versions = &selection["backend"]["versions"];
        let first_line = |name: &str| {
            versions[name]["stdout_tail"]
                .as_str()
                .or_else(|| versions[name]["stdout"].as_str())
                .and_then(|text| text.lines().next())
                .map(str::to_string)
        };
        selections.push(LintSelection {
            rule_id: check["rule_id"].as_str().unwrap_or_default().into(),
            profile_id: profile_id.clone(),
            profile_version: selection["identity"]["version"]
                .as_u64()
                .unwrap_or_default(),
            registry_digest: selection["identity"]["registry_digest"]
                .as_str()
                .unwrap_or_default()
                .into(),
            target_selection: selection["scope"]["target_selection"]
                .as_str()
                .unwrap_or_default()
                .into(),
            all_targets: selection["scope"]["all_targets"] == true,
            execution_attempted: selection["execution_attempted"] == true,
            tested_backend_version_match: selection["tested_backend_version_match"].as_bool(),
            clippy_version: first_line("clippy_driver"),
            rustc_version: first_line("rustc"),
        });
        selected.extend(
            selection["selected_lints"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|lint| LintSelected {
                    profile_id: profile_id.clone(),
                    name: lint["name"].as_str().unwrap_or_default().into(),
                    requested_level: lint["requested_level"].as_str().unwrap_or_default().into(),
                    default_level_observed: lint["default_level_observed"]
                        .as_str()
                        .map(str::to_string),
                    local_override_possible: lint["local_override_possible"] == true,
                }),
        );
        overrides.extend(
            selection["local_overrides"]["records"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|record| LintOverride {
                    path: record["path"].as_str().unwrap_or_default().into(),
                    line: record["line"].as_u64().unwrap_or_default(),
                    column: record["column"].as_u64().unwrap_or_default(),
                    level: record["level"].as_str().unwrap_or_default().into(),
                    lints: record["lints"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(","),
                    reason: record["reason"].as_str().map(str::to_string),
                    conditional: record["conditional"] == true,
                }),
        );
    }
    rows.add(selections).add(selected).add(overrides);
}

#[cfg(test)]
mod tests {
    use crate::schema::Finding;
    use serde_json::json;

    #[test]
    fn columns_are_typed_and_rule_specific_fields_become_detail() {
        let finding = Finding::from_value(&json!({
            "id": "rqlens:abc:1", "rule_id": "rust.reliability.unwrap", "message": "unwrap",
            "severity": "warning", "path": "src/lib.rs", "line": 3, "scope": "production",
            "measurement_confidence": {"complete": true}, "behavior_id": "b1", "status": "timed-out"
        }));
        assert_eq!(finding.line, Some(3));
        assert_eq!(finding.level(), "warning");
        assert!(!finding.waivable());
        assert_eq!(finding.detail_value(), json!({"behavior_id": "b1"}));
        let blocked = Finding {
            disposition: Some("block".into()),
            ..finding
        };
        assert_eq!(blocked.level(), "error");
    }
}
