//! Current evidence as read from `lens.db`: per-tool availability and rows.
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;

use crate::config::LensConfig;
use crate::schema::{Artifact, ArtifactGap, Finding, PracticeCheck};
use crate::store::{Store, Table};

pub(crate) mod coverage;

/// Tools whose rows include findings, in report order.
pub(crate) const FINDING_TOOLS: [&str; 7] = [
    "balance-risk",
    "api-health",
    "reliability",
    "architecture-rules",
    "test-quality",
    "practices",
    "practices-slow",
];

/// Whether a tool's stored evidence can be used: measured, from the current
/// inputs, and complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum InputStatus {
    Missing,
    Stale,
    Partial,
    Available,
}

#[derive(Serialize)]
pub(crate) struct InputState {
    pub(crate) status: InputStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

impl InputState {
    pub(crate) fn new(status: InputStatus, reason: Option<String>) -> Self {
        Self { status, reason }
    }
}

pub(crate) struct Evidence {
    store: Store,
    artifacts: BTreeMap<String, Artifact>,
    current_digest: String,
}

impl Evidence {
    /// Evidence judged against the inputs as they are now.
    pub(crate) fn load(config: &LensConfig) -> Result<Self> {
        Self::at(config, &config.input_fingerprint("evidence"))
    }

    /// Evidence judged against the inputs `fingerprint` describes, such as a
    /// snapshot that a later check proves still current.
    pub(crate) fn at(config: &LensConfig, fingerprint: &serde_json::Value) -> Result<Self> {
        let store = Store::open(&config.output_dir)?;
        let artifacts = store
            .read(Store::all_rows_with_tool::<Artifact>)?
            .into_iter()
            .collect();
        Ok(Self {
            store,
            artifacts,
            current_digest: fingerprint["digest"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// Whether `tool` has current, complete evidence.
    pub(crate) fn state(&self, tool: &str) -> InputState {
        classify(
            tool,
            self.artifacts.get(tool),
            || self.rows::<ArtifactGap>(tool).unwrap_or_default(),
            &self.current_digest,
        )
    }

    pub(crate) fn rows<T: Table>(&self, tool: &str) -> Result<Vec<T>> {
        self.store.read(|store| store.rows(tool))
    }

    /// Every tool's rows of `T`, tagged with the tool that wrote them.
    pub(crate) fn tagged_rows<T: Table>(&self) -> Result<Vec<(String, T)>> {
        self.store.read(Store::all_rows_with_tool)
    }

    pub(crate) fn findings(&self, tool: &str) -> Result<Vec<Finding>> {
        self.rows(tool)
    }

    /// Practice checks of both tiers.
    pub(crate) fn checks(&self) -> Result<Vec<PracticeCheck>> {
        let mut checks = self.rows("practices")?;
        checks.extend(self.rows("practices-slow")?);
        Ok(checks)
    }
}

/// Availability of one tool's artifact row against the current input digest.
pub(crate) fn classify(
    tool: &str,
    artifact: Option<&Artifact>,
    gaps: impl FnOnce() -> Vec<ArtifactGap>,
    current_digest: &str,
) -> InputState {
    let Some(artifact) = artifact else {
        return InputState::new(
            InputStatus::Missing,
            Some(format!("{tool} has not been measured")),
        );
    };
    if artifact.input_digest != current_digest {
        return InputState::new(
            InputStatus::Stale,
            Some(format!(
                "{tool} was measured from different inputs; rerun measurement"
            )),
        );
    }
    if !artifact.input_complete || !artifact.complete {
        let gaps = gaps()
            .into_iter()
            .filter(|gap| gap.kind != "required")
            .map(|gap| gap.detail)
            .collect::<Vec<_>>();
        return InputState::new(
            InputStatus::Partial,
            (!gaps.is_empty()).then(|| gaps.join("; ")),
        );
    }
    InputState::new(InputStatus::Available, None)
}

/// Availability of `tool` as seen inside a transaction (current run included).
pub(crate) fn state_in(
    transaction: &crate::store::Transaction<'_>,
    tool: &str,
    current_digest: &str,
) -> InputState {
    let artifact = transaction
        .rows::<Artifact>(tool)
        .ok()
        .and_then(|mut rows| rows.pop());
    classify(
        tool,
        artifact.as_ref(),
        || transaction.rows::<ArtifactGap>(tool).unwrap_or_default(),
        current_digest,
    )
}

impl Evidence {
    /// Whether an API rule could be evaluated: the producing tool must be
    /// current with complete provenance, then its stored coverage decides.
    pub(crate) fn api_rule_unavailability(&self, rule: &str) -> Option<String> {
        let tool = crate::findings::api::tool(rule)?;
        let Some(artifact) = self.artifacts.get(tool) else {
            return Some(format!("{tool}: missing/invalid API evidence"));
        };
        if artifact.input_digest != self.current_digest || !artifact.input_complete {
            return Some("API evidence has stale/incomplete provenance".into());
        }
        match self
            .rows::<crate::schema::ApiRuleCoverage>(tool)
            .unwrap_or_default()
            .into_iter()
            .find(|coverage| coverage.rule_id == rule)
        {
            Some(coverage) => coverage.reason.filter(|_| !coverage.evaluation_complete),
            None => Some("required evidence missing".into()),
        }
    }

    /// Evaluation coverage of every native and profile API rule.
    pub(crate) fn api_rule_coverage(&self) -> serde_json::Value {
        let registry = crate::findings::api::contracts();
        std::iter::once(crate::findings::api::DOCS_RULE)
            .chain(
                registry["profile_rules"]
                    .as_object()
                    .into_iter()
                    .flat_map(|rules| rules.keys().map(String::as_str)),
            )
            .map(|rule| {
                let reason = self.api_rule_unavailability(rule);
                (
                    rule.to_string(),
                    serde_json::json!({"counting_unit": crate::findings::api::counting_unit(rule),
                        "evaluation_complete": reason.is_none(), "reason": reason}),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
}
