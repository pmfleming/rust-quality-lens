//! Which tables hold rows of which tool, written in the same transaction as
//! the rows themselves. Clearing a tool deletes from those tables only, so
//! it neither visits the other tables nor needs a `tool` index on each
//! table to find nothing there quickly; an empty publication still finds
//! and clears the tool's earlier rows.
use anyhow::{Context, Result, ensure};
use futures_lite::future::block_on;
use std::cell::RefCell;
use std::collections::BTreeSet;
use turso::{Connection, Value};

/// The occupancy table: one row per tool and table it has rows in.
pub(super) const DDL: &str =
    "CREATE TABLE \"tool_table\"(tool TEXT NOT NULL, name TEXT NOT NULL) STRICT;";

/// Occupancy rows this transaction knows to be present.
#[derive(Default)]
pub(super) struct Occupancy {
    known: RefCell<BTreeSet<(String, &'static str)>>,
}

impl Occupancy {
    /// Records that `tool` has rows in `table`, once per transaction.
    pub(super) fn record(
        &self,
        connection: &Connection,
        tool: &str,
        table: &'static str,
    ) -> Result<()> {
        let key = (tool.to_string(), table);
        if self.known.borrow().contains(&key) {
            return Ok(());
        }
        let parameters = || [Value::Text(tool.into()), Value::Text(table.into())];
        let (_, present) = super::query_values(
            connection,
            "SELECT 1 FROM \"tool_table\" WHERE tool = ?1 AND name = ?2",
            parameters(),
        )?;
        if present.is_empty() {
            block_on(connection.execute(
                "INSERT INTO \"tool_table\"(tool, name) VALUES (?1, ?2)",
                parameters(),
            ))
            .with_context(|| format!("recording {table} rows of {tool}"))?;
        }
        self.known.borrow_mut().insert(key);
        Ok(())
    }

    /// Whether `tool` has rows in any table.
    pub(super) fn holds(&self, connection: &Connection, tool: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM \"tool_table\" WHERE tool = ?1 LIMIT 1";
        let (_, present) = super::query_values(connection, sql, [tool])?;
        Ok(!present.is_empty())
    }

    /// Deletes every row `tool` has in any table, and its occupancy.
    pub(super) fn clear(&self, connection: &Connection, tool: &str) -> Result<()> {
        let (_, tables) = super::query_values(
            connection,
            "SELECT name FROM \"tool_table\" WHERE tool = ?1",
            [tool],
        )?;
        for table in tables {
            let [Value::Text(table)] = table.as_slice() else {
                anyhow::bail!("occupancy of {tool} names no table");
            };
            ensure!(
                table
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_'),
                "occupancy of {tool} names an invalid table {table:?}"
            );
            block_on(
                connection.execute(format!("DELETE FROM \"{table}\" WHERE tool = ?1"), [tool]),
            )
            .with_context(|| format!("clearing {table} rows of {tool}"))?;
        }
        block_on(connection.execute("DELETE FROM \"tool_table\" WHERE tool = ?1", [tool]))
            .with_context(|| format!("clearing the occupancy of {tool}"))?;
        self.known.borrow_mut().retain(|(owner, _)| owner != tool);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::schema::{CloneGroup, CloneInstance};
    use crate::store::Store;
    use anyhow::Result;

    fn group(id: &str) -> CloneGroup {
        CloneGroup {
            hash: id.into(),
            ..CloneGroup::default()
        }
    }

    #[test]
    fn clearing_a_tool_removes_its_rows_from_the_tables_it_filled_only() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path())?;
        let occupied = |tool: &str| -> Result<Vec<serde_json::Value>> {
            store.query_json(&format!(
                "SELECT name FROM tool_table WHERE tool = '{tool}' ORDER BY name"
            ))
        };
        store.transaction(|tx| {
            tx.insert("a", &[group("a1"), group("a2")])?;
            tx.insert("a", &[CloneInstance::default()])?;
            tx.insert("a", &[group("a3")])?;
            tx.insert("b", &[group("b1")])
        })?;
        assert_eq!(
            occupied("a")?.len(),
            2,
            "one row per table, however many inserts"
        );
        // An empty publication still clears the earlier rows.
        store.transaction(|tx| tx.clear("a"))?;
        assert!(store.rows::<CloneGroup>("a")?.is_empty());
        assert!(store.rows::<CloneInstance>("a")?.is_empty());
        assert!(occupied("a")?.is_empty());
        assert_eq!(store.rows::<CloneGroup>("b")?, vec![group("b1")]);

        // A failed publication rolls occupancy back with the rows.
        let failed = store.transaction::<()>(|tx| {
            tx.clear("b")?;
            tx.insert("b", &[CloneInstance::default()])?;
            assert!(
                tx.rows::<CloneGroup>("b")?.is_empty(),
                "reads see the clear"
            );
            anyhow::bail!("producer failed")
        });
        assert!(failed.is_err());
        assert_eq!(
            occupied("b")?,
            vec![serde_json::json!({"name": "clone_group"})]
        );
        assert_eq!(store.rows::<CloneGroup>("b")?.len(), 1);
        store.transaction(|tx| {
            tx.clear("b")?;
            tx.insert("b", &[group("b2")])?;
            tx.clear("b")?;
            tx.insert("b", &[group("b3")])
        })?;
        assert_eq!(store.rows::<CloneGroup>("b")?, vec![group("b3")]);
        assert_eq!(occupied("b")?.len(), 1);
        Ok(())
    }
}
