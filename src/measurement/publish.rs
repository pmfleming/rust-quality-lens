//! Publish a measurement run in one store transaction, so an input change or
//! producer failure cannot replace previous evidence with a partial run.
use anyhow::{Result, ensure};
use serde_json::Value;

use crate::config::LensConfig;
use crate::schema::Header;
use crate::store::Store;
use crate::util::write_json;

/// One tool's finished evidence awaiting publication.
pub(crate) struct Publication {
    pub(crate) tool: String,
    pub(crate) file: String,
    pub(crate) document: Value,
}

impl Publication {
    pub(crate) fn new(tool: String, file: &str, document: Value) -> Self {
        Self {
            tool,
            file: file.to_string(),
            document,
        }
    }
}

/// Re-checks the input snapshot, then atomically replaces every published
/// tool's rows. Files are written only after the transaction commits.
pub(crate) fn publish(
    config: &LensConfig,
    snapshot: &super::InputSnapshot,
    publications: &[Publication],
) -> Result<()> {
    let store = Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        snapshot.ensure_unchanged(config)?;
        for publication in publications {
            ensure!(
                publication.file.ends_with(".json") && !publication.file.contains(['/', '\\', ':']),
                "artifact must be a JSON basename"
            );
            transaction.clear(&publication.tool)?;
            let (findings, checks) = crate::findings::rows::published_rows(
                config,
                &publication.file,
                &publication.document,
            );
            transaction.insert(&publication.tool, &findings)?;
            transaction.insert(&publication.tool, &checks)?;
            if let Some(confidence) = publication.document.get("measurement_confidence") {
                Header::new(confidence, &snapshot.fingerprint, &snapshot.toolchain)
                    .publish(transaction, &publication.tool)?;
            }
        }
        Ok(())
    })?;
    for publication in publications {
        write_json(
            &config.output_dir.join(&publication.file),
            &publication.document,
        )?;
    }
    Ok(())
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
        let file: serde_json::Value = serde_json::from_str(&fs::read_to_string(
            config.output_dir.join("hotspots.json"),
        )?)?;
        assert_eq!(file["measurement_confidence"]["complete"], true);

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
