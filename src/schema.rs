//! Every evidence table, declared once. `TABLES` is the complete schema.
mod balance;
mod clones;
mod cohesion;
mod coverage;
mod practices;
mod profiles;
mod research;
mod review;
mod scores;
mod semantic;
mod side;
mod testing;
mod tests;
pub(crate) use balance::{BalanceFunction, BalancePair, BalanceSummary};
pub(crate) use clones::{
    CloneClassSummary, CloneGroup, CloneInstance, CloneSummary, EscapeCount, EscapeHatch,
    EscapeLocation,
};
pub(crate) use cohesion::{
    CoChange, CohesionSummary, MaintenanceWindow, ModuleAuthor, ModuleCohesion, ModuleOwnership,
    PreviousOwnerActivity, TypeCohesion, TypeCohesionMethod,
};
pub(crate) use coverage::{CoverageLine, CoverageMetric, FunctionRisk, LINE_MODEL};
pub(crate) use practices::{
    ApiCoverageFile, ApiDocumentation, ApiRuleCoverage, LintOverride, LintSelected, LintSelection,
    PracticeMetric, PracticeSummary,
};
pub(crate) use profiles::{
    CompatibilityResult, ProfileSummary, ResourceArtifact, ResourceBudget, ResourceMetric,
    ResourceObservation, ResourceResult,
};
pub(crate) use research::{
    CalibrationDistribution, CalibrationHotspot, CalibrationProject, CalibrationThreshold,
    ValidationProject,
};
pub(crate) use review::{ReviewChange, ReviewEntrypoint, ReviewFile, ReviewFindingId, ReviewRun};
pub(crate) use scores::{
    FunctionHotspot, Halstead, Leverage, Locality, MapEdge, MapInput, MapNode, ModuleHotspot,
    ModuleIdentity, ScoreComponent, TypeHealth,
};
pub(crate) use semantic::{
    ApiContext, ApiDependency, ApiExport, ApiInventory, ApiItem, ApiRelationship, ExpansionSummary,
    GeneratedDeclaration, MacroExpansion,
};
pub(crate) use side::{
    Benchmark, BenchmarkRun, ExternalMetric, ExternalReport, OperationalSignal, RepositoryOutcome,
    TelemetryWindow,
};
pub(crate) use testing::{
    BehaviorObservation, BehaviorReview, ContextualEvidence, FaultExperiment, TestQuality,
    TestingCandidate, TestingPolicyReview,
};
pub(crate) use tests::{TestCase, TestLayer, TestObservation, TestRun};

use crate::store::{Table, TableSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One row per published tool: provenance, toolchain and completeness.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Artifact {
    pub(crate) complete: bool,
    pub(crate) confidence_scope: Option<String>,
    pub(crate) inventory_scope: Option<String>,
    pub(crate) measured_at: String,
    pub(crate) generator_version: String,
    pub(crate) input_digest: String,
    pub(crate) input_complete: bool,
    pub(crate) model_id: String,
    pub(crate) model_version: i64,
    pub(crate) toolchain: crate::toolchain::ToolchainSnapshot,
}

impl Table for Artifact {
    const NAME: &'static str = "artifact";
}

/// Why an artifact is partial, or what it required. `kind` is one of
/// `required`, `missing`, `stale` or `unsupported`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ArtifactGap {
    pub(crate) kind: String,
    pub(crate) detail: String,
}

impl Table for ArtifactGap {
    const NAME: &'static str = "artifact_gap";
}

/// Observed input counts behind an artifact's completeness decision, and
/// the scalar values of the confidence's detail groups as `group.name`.
/// For tools that read semantic identity, `semantic_identity.*` includes
/// the limit of the evidence's scope, which does not make it partial:
/// `inactive_reference_count` references in code the measured target does
/// not compile, left out of the dependency graph, `inactive_conditions`
/// (`condition: count; …`) and `cfg_scope`, the target, features and
/// `cfg(test)` they were judged for; and the weaker class of unresolved
/// reference, which does not make it partial either: `macros_built`,
/// whether the analyzer ran with the project's build scripts and procedural
/// macros built, and, when it did not, `unresolved_without_macros_count`
/// method calls and field accesses it found no definition for, their sites
/// in `unresolved_without_macros` (`path:line:column name, …`, the column
/// from 1 in the UTF-16 units the analyzer was asked in) and a note
/// in `unresolved_without_macros_note`. They count in `unresolved_count`.
/// When rust-analyzer ran, the references that do make the evidence partial
/// are `unresolved_gap_count`, exactly, with the first 200 of their sites in
/// `unresolved_gap_sites` (`path:line:column name (status), …`).
/// Evidence whose graph the syntax fallback made, without rust-analyzer
/// (`backend` `syntax_fallback`), also has `syntax_fallback_version`, the
/// version of the rule that read its paths into edges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ArtifactInput {
    pub(crate) name: String,
    pub(crate) count: Option<i64>,
    pub(crate) text: Option<String>,
}

impl Table for ArtifactInput {
    const NAME: &'static str = "artifact_input";
}

/// What a `measure` publication was produced from besides its input
/// fingerprint, so that a later run can tell whether it is still current.
/// Not part of the tool's row digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ArtifactBasis {
    /// Digest of the tool's rows, as run history records it.
    pub(crate) rows_digest: String,
    /// The rqlens executable that produced them.
    pub(crate) generator_build: String,
    /// What the tool read outside the fingerprint: rust-analyzer and its
    /// surroundings, Git's version and configuration; `None` when unknown.
    pub(crate) environment_digest: Option<String>,
    /// Whether the evidence may be reused: a static tool whose every read
    /// of other tools' evidence is recorded in `evidence_read`.
    pub(crate) reusable: bool,
}

impl Table for ArtifactBasis {
    const NAME: &'static str = "artifact_basis";
}

/// Another tool's evidence that a publication read, with the digest of its
/// rows at the time; `None` when that tool had no evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EvidenceRead {
    pub(crate) evidence: String,
    pub(crate) rows_digest: Option<String>,
}

impl Table for EvidenceRead {
    const NAME: &'static str = "evidence_read";
}

/// One finding from any producer. `detail` holds rule-specific fields as
/// JSON for display only; policy, SARIF and scoring never read it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) identity_version: String,
    pub(crate) rule_id: String,
    pub(crate) message: String,
    pub(crate) severity: String,
    pub(crate) disposition: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) category: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) scope: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) line: Option<i64>,
    /// From 1, in Unicode code points (characters), the unit SARIF output
    /// declares: as rustc and Clippy report it, a syntax span's character
    /// column plus one, or as an imported report gives it.
    pub(crate) column: Option<i64>,
    pub(crate) package_name: Option<String>,
    pub(crate) target_name: Option<String>,
    pub(crate) module_key: Option<String>,
    pub(crate) help_uri: Option<String>,
    pub(crate) counting_unit: Option<String>,
    /// Diagnostic or lint code for compiler and Clippy findings.
    pub(crate) code: Option<String>,
    pub(crate) policy_selected: bool,
    pub(crate) detail: Option<String>,
}

impl Table for Finding {
    const NAME: &'static str = "finding";
}

/// One executed or skipped practice check (rustfmt, clippy, tests, ...).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PracticeCheck {
    pub(crate) rule_id: String,
    pub(crate) title: String,
    pub(crate) status: String,
    pub(crate) severity: String,
    pub(crate) category: String,
    pub(crate) help_uri: Option<String>,
    pub(crate) tool_name: Option<String>,
    pub(crate) tool_version: Option<String>,
    pub(crate) command: Option<String>,
    pub(crate) exit_code: Option<i64>,
    pub(crate) duration_ms: Option<i64>,
    pub(crate) reason: Option<String>,
    pub(crate) lint_profile: Option<String>,
    /// For the test check: `executed`, `shared` or `reused` (as
    /// `test_run.observation`), when the observed execution started and its
    /// run in run history.
    pub(crate) observation: Option<String>,
    pub(crate) observed_at: Option<String>,
    pub(crate) observed_run: Option<String>,
}

impl Table for PracticeCheck {
    const NAME: &'static str = "practice_check";
}

/// One RQL capability's state for this project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AdoptionCapability {
    pub(crate) capability: String,
    /// `fast` (every run) or `slow` (periodic).
    pub(crate) tier: String,
    pub(crate) applicable: bool,
    /// `enabled`, `fresh`, `aging`, `stale`, `never-run`, `unknown-age`,
    /// `missing`, `opted-out` or `not-applicable`.
    pub(crate) status: String,
    /// Why it does not apply, the opt-out reason, or how to enable it.
    pub(crate) detail: Option<String>,
    /// Rust lines changed since a slow check last ran.
    pub(crate) changed_lines: Option<u64>,
    pub(crate) changed_percent: Option<f64>,
    pub(crate) since_revision: Option<String>,
    /// What `enforce` does: `ok`, `warn` or `fail`.
    pub(crate) gate: String,
}

impl Table for AdoptionCapability {
    const NAME: &'static str = "adoption_capability";
}

/// Outcome of the latest `check` or `enforce`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PolicyOutcome {
    pub(crate) passed: bool,
    pub(crate) enabled_policies: String,
    pub(crate) failed_policies: String,
    pub(crate) max_total_score: f64,
}

impl Table for PolicyOutcome {
    const NAME: &'static str = "policy_outcome";
}

/// One configured policy rule evaluation from the latest check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PolicyRule {
    pub(crate) rule_id: String,
    pub(crate) level: String,
    pub(crate) maximum: i64,
    pub(crate) counting_unit: Option<String>,
    pub(crate) observed: Option<i64>,
    pub(crate) excluded: i64,
    pub(crate) status: String,
    pub(crate) reason: Option<String>,
}

impl Table for PolicyRule {
    const NAME: &'static str = "policy_rule";
}

/// One unmet evidence requirement from the latest check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PolicyInputFailure {
    pub(crate) policy: String,
    pub(crate) artifact: Option<String>,
    pub(crate) status: String,
    pub(crate) reason: Option<String>,
}

impl Table for PolicyInputFailure {
    const NAME: &'static str = "policy_input_failure";
}

/// The complete set of tables in `lens.db`.
pub(crate) const TABLES: &[TableSpec] = &[
    TableSpec::of::<Artifact>(),
    TableSpec::of::<ArtifactGap>(),
    TableSpec::of::<ArtifactInput>(),
    TableSpec::of::<ArtifactBasis>(),
    TableSpec::of::<EvidenceRead>(),
    TableSpec::of::<Finding>(),
    TableSpec::of::<PracticeCheck>(),
    TableSpec::of::<PolicyOutcome>(),
    TableSpec::of::<PolicyRule>(),
    TableSpec::of::<PolicyInputFailure>(),
    TableSpec::of::<ModuleHotspot>(),
    TableSpec::of::<FunctionHotspot>(),
    TableSpec::of::<ScoreComponent>(),
    TableSpec::of::<Halstead>(),
    TableSpec::of::<CloneGroup>(),
    TableSpec::of::<CloneInstance>(),
    TableSpec::of::<CloneSummary>(),
    TableSpec::of::<CloneClassSummary>(),
    TableSpec::of::<EscapeHatch>(),
    TableSpec::of::<EscapeCount>(),
    TableSpec::of::<EscapeLocation>(),
    TableSpec::of::<TypeHealth>(),
    TableSpec::of::<CoverageMetric>(),
    TableSpec::of::<CoverageLine>(),
    TableSpec::of::<FunctionRisk>(),
    TableSpec::of::<TestCase>(),
    TableSpec::of::<TestLayer>(),
    TableSpec::of::<TestRun>(),
    TableSpec::of::<TestObservation>(),
    TableSpec::of::<Locality>(),
    TableSpec::of::<Leverage>(),
    TableSpec::of::<ModuleCohesion>(),
    TableSpec::of::<CohesionSummary>(),
    TableSpec::of::<TypeCohesion>(),
    TableSpec::of::<TypeCohesionMethod>(),
    TableSpec::of::<MaintenanceWindow>(),
    TableSpec::of::<ModuleOwnership>(),
    TableSpec::of::<ModuleAuthor>(),
    TableSpec::of::<CoChange>(),
    TableSpec::of::<PreviousOwnerActivity>(),
    TableSpec::of::<MapNode>(),
    TableSpec::of::<MapEdge>(),
    TableSpec::of::<MapInput>(),
    TableSpec::of::<ApiRuleCoverage>(),
    TableSpec::of::<ApiDocumentation>(),
    TableSpec::of::<PracticeMetric>(),
    TableSpec::of::<PracticeSummary>(),
    TableSpec::of::<LintSelection>(),
    TableSpec::of::<LintSelected>(),
    TableSpec::of::<LintOverride>(),
    TableSpec::of::<ApiCoverageFile>(),
    TableSpec::of::<TestQuality>(),
    TableSpec::of::<TestingPolicyReview>(),
    TableSpec::of::<BehaviorReview>(),
    TableSpec::of::<BehaviorObservation>(),
    TableSpec::of::<TestingCandidate>(),
    TableSpec::of::<FaultExperiment>(),
    TableSpec::of::<ContextualEvidence>(),
    TableSpec::of::<BalanceSummary>(),
    TableSpec::of::<BalancePair>(),
    TableSpec::of::<BalanceFunction>(),
    TableSpec::of::<ApiInventory>(),
    TableSpec::of::<ApiContext>(),
    TableSpec::of::<ApiItem>(),
    TableSpec::of::<ApiExport>(),
    TableSpec::of::<ApiDependency>(),
    TableSpec::of::<ApiRelationship>(),
    TableSpec::of::<ExpansionSummary>(),
    TableSpec::of::<MacroExpansion>(),
    TableSpec::of::<GeneratedDeclaration>(),
    TableSpec::of::<BenchmarkRun>(),
    TableSpec::of::<Benchmark>(),
    TableSpec::of::<TelemetryWindow>(),
    TableSpec::of::<OperationalSignal>(),
    TableSpec::of::<RepositoryOutcome>(),
    TableSpec::of::<ExternalReport>(),
    TableSpec::of::<ExternalMetric>(),
    TableSpec::of::<CalibrationProject>(),
    TableSpec::of::<CalibrationDistribution>(),
    TableSpec::of::<CalibrationThreshold>(),
    TableSpec::of::<CalibrationHotspot>(),
    TableSpec::of::<ValidationProject>(),
    TableSpec::of::<ProfileSummary>(),
    TableSpec::of::<CompatibilityResult>(),
    TableSpec::of::<ResourceResult>(),
    TableSpec::of::<ResourceObservation>(),
    TableSpec::of::<ResourceMetric>(),
    TableSpec::of::<ResourceBudget>(),
    TableSpec::of::<ResourceArtifact>(),
    TableSpec::of::<ReviewRun>(),
    TableSpec::of::<ReviewFile>(),
    TableSpec::of::<ReviewChange>(),
    TableSpec::of::<ReviewEntrypoint>(),
    TableSpec::of::<ReviewFindingId>(),
    TableSpec::of::<AdoptionCapability>(),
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
        Self {
            artifact: Artifact::new(confidence, fingerprint, toolchain),
            gaps: ArtifactGap::all(confidence),
            inputs: ArtifactInput::all(confidence),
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

impl Artifact {
    fn new(
        confidence: &Value,
        fingerprint: &Value,
        toolchain: &crate::toolchain::ToolchainSnapshot,
    ) -> Self {
        let text = |key: &str| confidence[key].as_str().map(str::to_string);
        Self {
            complete: confidence["complete"] == true,
            confidence_scope: text("confidence_scope"),
            inventory_scope: text("inventory_scope"),
            measured_at: crate::clock::now_rfc3339(),
            generator_version: env!("CARGO_PKG_VERSION").to_string(),
            input_digest: fingerprint["digest"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            input_complete: fingerprint["complete"] == true,
            model_id: crate::measurement::MODEL_ID.to_string(),
            model_version: i64::try_from(crate::measurement::MODEL_VERSION).unwrap_or(i64::MAX),
            toolchain: toolchain.clone(),
        }
    }
}

impl ArtifactGap {
    /// The required, missing, stale and unsupported inputs a confidence names.
    fn all(confidence: &Value) -> Vec<Self> {
        let mut gaps = Vec::new();
        for (key, kind) in [
            ("required_inputs", "required"),
            ("missing_input", "missing"),
            ("stale_input", "stale"),
            ("unsupported_pattern", "unsupported"),
        ] {
            for detail in confidence[key].as_array().into_iter().flatten() {
                gaps.push(Self {
                    kind: kind.to_string(),
                    detail: detail
                        .as_str()
                        .map_or_else(|| detail.to_string(), str::to_string),
                });
            }
        }
        gaps
    }
}

impl ArtifactInput {
    /// The observed inputs a confidence counts, and its other detail groups'
    /// scalar values (for example type_identity) as `group.name`.
    fn all(confidence: &Value) -> Vec<Self> {
        let detail_groups = confidence
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| value.is_object() && key.as_str() != "observed_inputs")
            .flat_map(|(group, value)| {
                value
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(move |(name, value)| (format!("{group}.{name}"), value))
            });
        confidence["observed_inputs"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value))
            .chain(detail_groups)
            .filter(|(_, value)| !value.is_object() && !value.is_array())
            .map(|(name, value)| Self {
                name,
                count: value.as_i64().or_else(|| value.as_bool().map(i64::from)),
                text: (!value.is_i64() && !value.is_boolean()).then(|| {
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_string)
                }),
            })
            .collect()
    }
}
