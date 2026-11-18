//! Publish measurements in one store transaction, so an input change or
//! producer failure cannot replace previous evidence with a partial run.
use anyhow::{Result, ensure};
use serde_json::Value;

use super::{InputSnapshot, Rows};
use crate::config::LensConfig;
use crate::schema::Header;
use crate::store::Transaction;
use crate::util::write_json;

/// One tool's finished evidence awaiting publication.
pub(crate) struct Publication {
    pub(crate) tool: String,
    pub(crate) confidence: Option<Value>,
    pub(crate) rows: Rows,
    /// Legacy JSON artifact still written for producers not yet on tables.
    pub(crate) document: Option<(String, Value)>,
}

impl Publication {
    /// A legacy JSON document; its findings and checks are also stored as rows.
    pub(crate) fn new(tool: String, file: &str, document: Value) -> Self {
        Self {
            tool,
            confidence: document.get("measurement_confidence").cloned(),
            rows: Rows::default(),
            document: Some((file.to_string(), document)),
        }
    }

    /// Typed rows with the artifact's final confidence.
    pub(crate) fn rows(tool: String, confidence: Value, rows: Rows) -> Self {
        Self {
            tool,
            confidence: Some(confidence),
            rows,
            document: None,
        }
    }
}

/// Replaces one tool's evidence inside an open transaction.
pub(crate) fn publish_in(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    snapshot: &InputSnapshot,
    publication: &Publication,
) -> Result<()> {
    let tool = &publication.tool;
    transaction.clear(tool)?;
    if let Some(confidence) = &publication.confidence {
        Header::new(confidence, &snapshot.fingerprint, &snapshot.toolchain)
            .publish(transaction, tool)?;
    }
    publication.rows.insert(transaction, tool)?;
    if let Some((file, document)) = &publication.document {
        ensure!(
            file.ends_with(".json") && !file.contains(['/', '\\', ':']),
            "artifact must be a JSON basename"
        );
        crate::findings::rows::projected_rows(config, file, document).insert(transaction, tool)?;
        if !crate::findings::rows::PROJECTED_FILES.contains(&file.as_str()) {
            write_json(&config.output_dir.join(file), document)?;
        }
    }
    Ok(())
}

/// Re-checks the input snapshot, then atomically replaces every published
/// tool's rows. Returns the evidence store's path.
pub(crate) fn publish(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    publications: &[Publication],
) -> Result<std::path::PathBuf> {
    let store = crate::store::Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        snapshot.ensure_unchanged(config)?;
        publications
            .iter()
            .try_for_each(|publication| publish_in(transaction, config, snapshot, publication))
    })?;
    Ok(store.path().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::{Publication, publish};
    use crate::schema::{Artifact, ArtifactGap};
    use crate::store::Store;
    use crate::test_support::source_project;
    use anyhow::Result;
    use serde_json::json;
    use std::fs;

    #[test]
    fn changed_inputs_leave_previous_evidence_untouched() -> Result<()> {
        let (root, config) = source_project(Some("pub fn before() {}"))?;
        let confidence = |complete: bool, missing: &[&str]| {
            json!({"measurement_confidence": {"complete": complete, "partial": !complete,
                "confidence_scope": "syntax_facts", "required_inputs": ["rust_source_files"],
                "missing_input": missing, "observed_inputs": {"rust_source_files": 1}}})
        };
        let snapshot = super::super::InputSnapshot::capture(&config);
        publish(
            &config,
            &snapshot,
            &[Publication::new(
                "hotspots".into(),
                "hotspots.json",
                confidence(true, &[]),
            )],
        )?;
        let store = Store::open(&config.output_dir)?;
        let first = store.rows::<Artifact>("hotspots")?;
        assert_eq!(first.len(), 1);
        assert!(first[0].complete);
        assert_eq!(store.rows::<ArtifactGap>("hotspots")?.len(), 1);

        fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
        let replaced = [Publication::new(
            "hotspots".into(),
            "hotspots.json",
            confidence(false, &["late"]),
        )];
        assert!(publish(&config, &snapshot, &replaced).is_err());
        assert_eq!(store.rows::<Artifact>("hotspots")?, first);

        let fresh = super::super::InputSnapshot::capture(&config);
        publish(&config, &fresh, &replaced)?;
        let gaps = store.rows::<ArtifactGap>("hotspots")?;
        assert!(!store.rows::<Artifact>("hotspots")?[0].complete);
        assert!(
            gaps.iter()
                .any(|gap| gap.kind == "missing" && gap.detail == "late")
        );
        assert!(
            publish(
                &config,
                &fresh,
                &[Publication::new("x".into(), "../x.json", json!({}))]
            )
            .is_err()
        );
        Ok(())
    }
}
