//! Every evidence table, declared once. `TABLES` is the complete schema.
use crate::store::{TableSpec, table};
use serde_json::Value;

table! {
    /// One row per published tool: provenance, toolchain and completeness.
    pub(crate) struct Artifact in "artifact" {
        complete: bool,
        confidence_scope: Option<String>,
        inventory_scope: Option<String>,
        measured_at: String,
        generator_version: String,
        input_digest: String,
        input_complete: bool,
        model_id: String,
        model_version: i64,
        rustc_version: Option<String>,
        rustc_release: Option<String>,
        cargo_version: Option<String>,
        host: Option<String>,
        llvm_version: Option<String>,
        declared_rust_version: Option<String>,
        pinned_channel: Option<String>,
    }
}

table! {
    /// Why an artifact is partial, or what it required. `kind` is one of
    /// `required`, `missing`, `stale` or `unsupported`.
    pub(crate) struct ArtifactGap in "artifact_gap" {
        kind: String,
        detail: String,
    }
}

table! {
    /// Observed input counts behind an artifact's completeness decision.
    pub(crate) struct ArtifactInput in "artifact_input" {
        name: String,
        count: Option<i64>,
        text: Option<String>,
    }
}

table! {
    /// One finding from any producer. `detail` holds rule-specific fields as
    /// JSON for display only; policy, SARIF and scoring never read it.
    pub(crate) struct Finding in "finding" {
        id: String,
        identity_version: String,
        rule_id: String,
        message: String,
        severity: String,
        disposition: Option<String>,
        status: Option<String>,
        category: Option<String>,
        kind: Option<String>,
        scope: Option<String>,
        path: Option<String>,
        line: Option<i64>,
        column: Option<i64>,
        package_name: Option<String>,
        target_name: Option<String>,
        module_key: Option<String>,
        help_uri: Option<String>,
        counting_unit: Option<String>,
        policy_selected: bool,
        detail: Option<String>,
    }
}

table! {
    /// One executed or skipped practice check (rustfmt, clippy, tests, ...).
    pub(crate) struct PracticeCheck in "practice_check" {
        rule_id: String,
        title: String,
        status: String,
        severity: String,
        category: String,
        help_uri: Option<String>,
        tool_name: Option<String>,
        tool_version: Option<String>,
        command: Option<String>,
        exit_code: Option<i64>,
        duration_ms: Option<i64>,
        reason: Option<String>,
        lint_profile: Option<String>,
    }
}

table! {
    /// Outcome of the latest `check` or `enforce`.
    pub(crate) struct PolicyOutcome in "policy_outcome" {
        passed: bool,
        enabled_policies: String,
        failed_policies: String,
        max_total_score: f64,
    }
}

table! {
    /// One configured policy rule evaluation from the latest check.
    pub(crate) struct PolicyRule in "policy_rule" {
        rule_id: String,
        level: String,
        maximum: i64,
        counting_unit: Option<String>,
        observed: Option<i64>,
        excluded: i64,
        status: String,
        reason: Option<String>,
    }
}

table! {
    /// One unmet evidence requirement from the latest check.
    pub(crate) struct PolicyInputFailure in "policy_input_failure" {
        policy: String,
        artifact: Option<String>,
        status: String,
        reason: Option<String>,
    }
}

/// The complete set of tables in `lens.db`.
pub(crate) const TABLES: &[TableSpec] = &[
    TableSpec::of::<Artifact>(),
    TableSpec::of::<ArtifactGap>(),
    TableSpec::of::<ArtifactInput>(),
    TableSpec::of::<Finding>(),
    TableSpec::of::<PracticeCheck>(),
    TableSpec::of::<PolicyOutcome>(),
    TableSpec::of::<PolicyRule>(),
    TableSpec::of::<PolicyInputFailure>(),
];

/// Header rows describing one published artifact.
pub(crate) struct Header {
    pub(crate) artifact: Artifact,
    pub(crate) gaps: Vec<ArtifactGap>,
    pub(crate) inputs: Vec<ArtifactInput>,
}

impl Header {
    /// Builds header rows from an artifact's confidence, fingerprint and toolchain.
    pub(crate) fn new(
        confidence: &Value,
        fingerprint: &Value,
        toolchain: &crate::toolchain::ToolchainSnapshot,
    ) -> Self {
        let text = |key: &str| confidence[key].as_str().map(str::to_string);
        let mut gaps = Vec::new();
        for (key, kind) in [
            ("required_inputs", "required"),
            ("missing_input", "missing"),
            ("stale_input", "stale"),
            ("unsupported_pattern", "unsupported"),
        ] {
            for detail in confidence[key].as_array().into_iter().flatten() {
                gaps.push(ArtifactGap {
                    kind: kind.to_string(),
                    detail: detail
                        .as_str()
                        .map_or_else(|| detail.to_string(), str::to_string),
                });
            }
        }
        let inputs = confidence["observed_inputs"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| ArtifactInput {
                name: name.clone(),
                count: value.as_i64().or_else(|| value.as_bool().map(i64::from)),
                text: (!value.is_i64() && !value.is_boolean()).then(|| {
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_string)
                }),
            })
            .collect();
        Self {
            artifact: Artifact {
                complete: confidence["complete"] == true,
                confidence_scope: text("confidence_scope"),
                inventory_scope: text("inventory_scope"),
                measured_at: chrono::Utc::now().to_rfc3339(),
                generator_version: env!("CARGO_PKG_VERSION").to_string(),
                input_digest: fingerprint["digest"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                input_complete: fingerprint["complete"] == true,
                model_id: crate::measurement::MODEL_ID.to_string(),
                model_version: i64::try_from(crate::measurement::MODEL_VERSION).unwrap_or(i64::MAX),
                rustc_version: toolchain.rustc_version.clone(),
                rustc_release: toolchain.rustc_release.clone(),
                cargo_version: toolchain.cargo_version.clone(),
                host: toolchain.host.clone(),
                llvm_version: toolchain.llvm_version.clone(),
                declared_rust_version: toolchain.declared_rust_version.clone(),
                pinned_channel: toolchain.pinned_channel.clone(),
            },
            gaps,
            inputs,
        }
    }

    /// Replaces `tool`'s header rows inside a transaction.
    pub(crate) fn publish(
        &self,
        transaction: &crate::store::Transaction<'_>,
        tool: &str,
    ) -> anyhow::Result<()> {
        transaction.insert(tool, std::slice::from_ref(&self.artifact))?;
        transaction.insert(tool, &self.gaps)?;
        transaction.insert(tool, &self.inputs)
    }
}
