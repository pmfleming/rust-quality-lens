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
        let Some(artifact) = self.artifacts.get(tool) else {
            return InputState::new(
                InputStatus::Missing,
                Some(format!("{tool} has not been measured")),
            );
        };
        if artifact.input_digest != self.current_digest {
            return InputState::new(
                InputStatus::Stale,
                Some(format!(
                    "{tool} was measured from different inputs; rerun measurement"
                )),
            );
        }
        if !artifact.input_complete || !artifact.complete {
            let gaps = self
                .rows::<ArtifactGap>(tool)
                .unwrap_or_default()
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
