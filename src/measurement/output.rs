//! What a producer returns: typed rows plus the artifact's confidence.
use anyhow::Result;
use serde_json::{Map, Value};

use crate::store::{Table, Transaction};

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

    /// JSON view: the document itself, or rows keyed by table.
    pub(crate) fn json(&self) -> Value {
        match self {
            Self::Document(document) => document.clone(),
            Self::Rows(output) => {
                let mut value = output.rows.json();
                if let Some(confidence) = &output.confidence {
                    value["measurement_confidence"] = confidence.clone();
                }
                value
            }
        }
    }
}
