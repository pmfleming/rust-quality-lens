//! Current evidence as read from `lens.db`: per-tool availability and rows.
use anyhow::Result;
use std::collections::BTreeMap;

use crate::config::LensConfig;
use crate::contracts::{InputState, InputStatus};
use crate::schema::{Artifact, ArtifactGap, Finding, PracticeCheck};
use crate::store::{Store, Table};

/// Tools whose rows include findings, in report order.
pub(crate) const FINDING_TOOLS: [&str; 6] = [
    "balance-risk",
    "api-health",
    "reliability",
    "architecture-rules",
    "test-quality",
    "practices",
];

pub(crate) struct Evidence {
    store: Store,
    artifacts: BTreeMap<String, Artifact>,
    current_digest: String,
}

impl Evidence {
    pub(crate) fn load(config: &LensConfig) -> Result<Self> {
        let store = Store::open(&config.output_dir)?;
        let artifacts = store
            .all_rows_with_tool::<Artifact>()?
            .into_iter()
            .collect();
        Ok(Self {
            store,
            artifacts,
            current_digest: config.input_fingerprint()["digest"]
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
        self.store.rows(tool)
    }

    pub(crate) fn findings(&self, tool: &str) -> Result<Vec<Finding>> {
        self.store.rows(tool)
    }

    pub(crate) fn checks(&self) -> Result<Vec<PracticeCheck>> {
        self.store.rows("practices")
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
