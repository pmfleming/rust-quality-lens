//! Typed finding and practice-check rows, and their policy semantics.
use crate::config::{LensConfig, PolicyWaiver};
use crate::schema::{Finding, PracticeCheck};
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
            lint_profile: text(&check["lint_profile"]["identity"]),
        }
    }

    /// Whether the check actually executed with a definite outcome.
    pub(crate) fn executed(&self) -> bool {
        matches!(self.status.as_str(), "passed" | "failed")
    }
}

/// Finding and check rows for a published artifact, derived with the same
/// projections policy and SARIF previously applied to the document.
pub(crate) fn published_rows(
    config: &LensConfig,
    file: &str,
    document: &Value,
) -> (Vec<Finding>, Vec<PracticeCheck>) {
    if file == "rust_practices.json" {
        let projection = super::practices::project(config, Some(document));
        let checks = document["data"]["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(PracticeCheck::from_value)
            .collect();
        return (
            projection
                .findings
                .iter()
                .map(Finding::from_value)
                .collect(),
            checks,
        );
    }
    if !super::SOURCE_FILES.iter().any(|(name, _)| *name == file) {
        return (Vec::new(), Vec::new());
    }
    (
        super::source(config, file, Some(document))
            .iter()
            .map(Finding::from_value)
            .collect(),
        Vec::new(),
    )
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
