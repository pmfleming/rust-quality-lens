//! What a producer returns, typed rows plus the artifact's confidence, and
//! its publication: every tool's rows are replaced in one store
//! transaction, so an input change or producer failure cannot replace
//! previous evidence with a partial run.
use anyhow::Result;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

use super::InputSnapshot;
use crate::config::LensConfig;
use crate::schema::Header;
use crate::store::{Store, Table, Transaction};

mod produced;

/// Rows of one table, inserted for the producing tool on publish.
trait Batch {
    fn insert(&self, transaction: &Transaction<'_>, tool: &str) -> Result<()>;
    fn table(&self) -> &'static str;
    fn json(&self) -> Value;
    fn retain(&mut self, keep: &dyn Fn(&Value) -> bool);
}

impl<T: Table> Batch for Vec<T> {
    fn insert(&self, transaction: &Transaction<'_>, tool: &str) -> Result<()> {
        transaction.insert(tool, self)
    }

    fn table(&self) -> &'static str {
        T::NAME
    }

    fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn retain(&mut self, keep: &dyn Fn(&Value) -> bool) {
        Vec::retain(self, |row| {
            serde_json::to_value(row).is_ok_and(|row| keep(&row))
        });
    }
}

/// Typed rows of several tables.
#[derive(Default)]
pub(crate) struct Rows(Vec<Box<dyn Batch>>);

impl Rows {
    pub(crate) fn add<T: Table>(&mut self, rows: Vec<T>) -> &mut Self {
        self.0.push(Box::new(rows));
        self
    }

    pub(crate) fn insert(&self, transaction: &Transaction<'_>, tool: &str) -> Result<()> {
        self.0
            .iter()
            .try_for_each(|batch| batch.insert(transaction, tool))
    }

    /// Replaces `tool`'s rows in the evidence store in `output_dir` with
    /// these, for evidence published without a header. Returns the store's
    /// path.
    pub(crate) fn replace(&self, output_dir: &Path, tool: &str) -> Result<PathBuf> {
        Store::write_in(output_dir, |transaction| {
            transaction.clear(tool)?;
            self.insert(transaction, tool)
        })
    }

    /// Keeps only rows whose JSON form satisfies `keep`.
    pub(crate) fn retain(&mut self, keep: &dyn Fn(&Value) -> bool) {
        for batch in &mut self.0 {
            batch.retain(keep);
        }
    }

    /// Appends every batch of `other`.
    pub(crate) fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// Rows keyed by table name, for in-process consumers such as review.
    pub(crate) fn json(&self) -> Value {
        let mut tables = Map::new();
        for batch in &self.0 {
            let rows = tables
                .entry(batch.table())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let (Some(rows), Value::Array(more)) = (rows.as_array_mut(), batch.json()) {
                rows.extend(more);
            }
        }
        Value::Object(tables)
    }
}

/// A typed producer's result.
pub(crate) struct Output {
    /// Producer-specific completeness; `None` uses the tool's default inputs.
    pub(crate) confidence: Option<Value>,
    pub(crate) rows: Rows,
}

/// A producer's result while producers move from JSON documents to tables.
pub(crate) enum Produced {
    Document(Value),
    Rows(Output),
}

impl Produced {
    pub(crate) fn rows(rows: Rows) -> Self {
        Self::Rows(Output {
            confidence: None,
            rows,
        })
    }

    /// Typed rows whose completeness differs from the tool's default inputs.
    pub(crate) fn rows_with_confidence(rows: Rows, confidence: Value) -> Self {
        Self::Rows(Output {
            confidence: Some(confidence),
            rows,
        })
    }
}

/// One tool's finished evidence awaiting publication.
pub(crate) struct Publication {
    pub(crate) tool: String,
    pub(crate) confidence: Option<Value>,
    pub(crate) rows: Rows,
    /// A document producer's in-memory output, projected to rows on publish.
    pub(crate) document: Option<Value>,
}

impl Publication {
    /// A document producer's output, stored as the rows projected from it.
    pub(crate) fn new(tool: String, document: Value) -> Self {
        Self {
            tool,
            confidence: document.get("measurement_confidence").cloned(),
            rows: Rows::default(),
            document: Some(document),
        }
    }

    /// The rows a document producer's output projects to, judged against the
    /// inputs `fingerprint` describes; `None` for a typed producer.
    pub(crate) fn projected_rows(&self, config: &LensConfig, fingerprint: &Value) -> Option<Rows> {
        let document = self.document.as_ref()?;
        Some(crate::findings::rows::projected_rows(
            config,
            fingerprint,
            &self.tool,
            document,
        ))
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
    let mut publishing = crate::runs::phase("publish");
    transaction.clear(tool)?;
    if let Some(confidence) = &publication.confidence {
        Header::new(confidence, &snapshot.fingerprint, &snapshot.toolchain)
            .publish(transaction, tool)?;
    }
    publication.rows.insert(transaction, tool)?;
    if let Some(projected) = publication.projected_rows(config, &snapshot.fingerprint) {
        projected.insert(transaction, tool)?;
    }
    publishing.detail(format!("{} rows", transaction.digest(tool).0));
    drop(publishing);
    crate::runs::published(transaction, config, snapshot, tool);
    Ok(())
}

/// `complete`, or `partial (N gaps)`: how `tool`'s evidence in `store` stands.
pub(crate) fn status(store: &Store, tool: &str) -> Result<String> {
    let gaps = store.rows::<crate::schema::ArtifactGap>(tool)?;
    let gaps = gaps.iter().filter(|gap| gap.kind != "required").count();
    let artifacts = store.rows::<crate::schema::Artifact>(tool)?;
    Ok(
        if artifacts.first().is_some_and(|artifact| artifact.complete) {
            "complete".to_string()
        } else {
            format!("partial ({gaps} gaps)")
        },
    )
}

/// Re-checks the input snapshot, then atomically replaces every published
/// tool's rows. Returns the evidence store's path.
pub(crate) fn publish(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    publications: &[Publication],
) -> Result<PathBuf> {
    Store::write_in(&config.output_dir, |transaction| {
        snapshot.ensure_unchanged(config, "before publishing")?;
        publications
            .iter()
            .try_for_each(|publication| publish_in(transaction, config, snapshot, publication))
    })
}

/// Publishes one tool's rows judged against a snapshot that is not rechecked,
/// such as the one an imported report records.
pub(crate) fn publish_recorded(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    publication: &Publication,
) -> Result<PathBuf> {
    Store::write_in(&config.output_dir, |transaction| {
        publish_in(transaction, config, snapshot, publication)
    })
}

/// Publishes one tool's rows, judged against the inputs as they are now:
/// for commands whose evidence is not read from the measured inputs.
pub(crate) fn publish_now(
    config: &LensConfig,
    tool: &str,
    confidence: Value,
    rows: Rows,
) -> Result<PathBuf> {
    let publication = Publication::rows(tool.into(), confidence, rows);
    publish(config, &InputSnapshot::capture(config), &[publication])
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
            &[Publication::new("hotspots".into(), confidence(true, &[]))],
        )?;
        let store = Store::open(&config.output_dir)?;
        let first = store.rows::<Artifact>("hotspots")?;
        assert_eq!(first.len(), 1);
        assert!(first[0].complete);
        assert_eq!(store.rows::<ArtifactGap>("hotspots")?.len(), 1);

        fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}")?;
        let replaced = [Publication::new(
            "hotspots".into(),
            confidence(false, &["late"]),
        )];
        let error = publish(&config, &snapshot, &replaced).err();
        let error = error.map(|error| error.to_string()).unwrap_or_default();
        assert!(error.contains("modified src/lib.rs"), "{error}");
        assert_eq!(store.rows::<Artifact>("hotspots")?, first);

        let fresh = super::super::InputSnapshot::capture(&config);
        publish(&config, &fresh, &replaced)?;
        let gaps = store.rows::<ArtifactGap>("hotspots")?;
        assert!(!store.rows::<Artifact>("hotspots")?[0].complete);
        assert!(
            gaps.iter()
                .any(|gap| gap.kind == "missing" && gap.detail == "late")
        );
        Ok(())
    }

    #[test]
    fn files_added_removed_and_edited_during_a_measurement_are_named() -> Result<()> {
        let (root, config) = source_project(Some("pub fn a() {}"))?;
        let src = root.path().join("src");
        fs::write(src.join("old.rs"), "pub fn old() {}")?;
        let snapshot = super::super::InputSnapshot::capture(&config);
        fs::write(src.join("new.rs"), "pub fn new() {}")?;
        fs::remove_file(src.join("old.rs"))?;
        fs::write(src.join("lib.rs"), "pub fn b() {}")?;
        let error = snapshot.ensure_unchanged(&config, "before coverage");
        let error = format!(
            "{:#}",
            error.err().unwrap_or_else(|| anyhow::anyhow!("no error"))
        );
        assert!(
            error.starts_with("quality inputs changed during measurement;"),
            "{error}"
        );
        assert!(error.contains("detected before coverage;"), "{error}");
        assert!(
            error.ends_with(
                "changed files (1 added, 1 removed, 1 modified): \
                 added src/new.rs, removed src/old.rs, modified src/lib.rs"
            ),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn a_child_runs_only_between_two_passing_checks() -> Result<()> {
        let (root, config) = source_project(Some("pub fn a() {}"))?;
        let lib = root.path().join("src/lib.rs");
        let snapshot = super::super::InputSnapshot::capture(&config);
        let checkpoints = ["before child", "after child"];
        assert_eq!(snapshot.around(&config, checkpoints, || 7)?, 7);

        let during = snapshot.around(&config, checkpoints, || fs::write(&lib, "pub fn b() {}"));
        let error = format!(
            "{:#}",
            during.err().unwrap_or_else(|| anyhow::anyhow!("no error"))
        );
        assert!(error.contains("detected after child;"), "{error}");
        assert!(error.contains("modified src/lib.rs"), "{error}");

        let mut started = false;
        let before = snapshot.around(&config, checkpoints, || started = true);
        let error = format!(
            "{:#}",
            before.err().unwrap_or_else(|| anyhow::anyhow!("no error"))
        );
        assert!(error.contains("detected before child;"), "{error}");
        assert!(!started, "the child never starts on changed inputs");
        Ok(())
    }
}
