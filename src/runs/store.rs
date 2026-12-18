//! The run-history database: typed STRICT tables with declared keys, kept
//! across rqlens versions where it is cheap to do so.
//!
//! Each table is a `#[derive(Serialize, Deserialize)]` row struct with a
//! [`Record`] impl naming the table, its primary key and its parents. The
//! store keeps the DDL it generated for every table in `schema_object`. On
//! open, a table whose stored columns are a prefix of this binary's, with only
//! nullable columns added, is extended in place with `ADD COLUMN`; a database
//! written by a newer binary that only added nullable columns is used as it
//! is. Any other difference moves the file to the system temporary folder and
//! starts a fresh database. Views and indexes are derived, so they are simply
//! replaced when they differ.
use anyhow::{Context, Result, bail, ensure};
use futures_lite::future::block_on;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::time::Duration;
use turso::{Connection, Database, Value};

use crate::store::{
    ColumnSpec, column_ddl, encode, placeholders, query_values, quoted, traced_columns,
};

/// The result of checking a file's schema: `Err(reason)` means the file
/// must be moved aside.
type Compatible = std::result::Result<(), String>;

/// `PRAGMA application_id` of a run-history database ("RQLR").
const APPLICATION_ID: i64 = 0x5251_4c52;
/// How long a writer waits for another process's transaction.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// A log longer than this is truncated on open (`store::log`). Every
/// command commits several times, so the log starts over within each run
/// and stays at a few MB; past this bound something else kept it growing.
const LOG_BOUND_BYTES: u64 = 64 << 20;

/// A row struct stored as one STRICT table with a primary key.
pub(crate) trait Record: Serialize + DeserializeOwned + 'static {
    const NAME: &'static str;
    /// Primary-key columns.
    const KEY: &'static [&'static str];
    /// Declared foreign keys.
    const PARENTS: &'static [Parent] = &[];
}

/// A foreign key: `columns` reference `references` of `table`.
pub(crate) struct Parent {
    pub(crate) columns: &'static [&'static str],
    pub(crate) table: &'static str,
    pub(crate) references: &'static [&'static str],
}

/// Name, keys and traced columns of one registered table.
pub(crate) struct RecordSpec {
    pub(crate) name: &'static str,
    key: &'static [&'static str],
    parents: &'static [Parent],
    columns: fn() -> Result<&'static [ColumnSpec]>,
}

impl RecordSpec {
    pub(crate) const fn of<T: Record>() -> Self {
        Self {
            name: T::NAME,
            key: T::KEY,
            parents: T::PARENTS,
            columns: traced_columns::<T>,
        }
    }

    fn columns(&self) -> Result<&'static [ColumnSpec]> {
        (self.columns)().with_context(|| format!("tracing columns of {}", self.name))
    }

    /// Column definitions, one per line, as stored in `schema_object`.
    fn column_lines(&self) -> Result<Vec<String>> {
        Ok(self.columns()?.iter().map(column_ddl).collect())
    }

    /// Key and foreign-key clauses, as stored in `schema_object`.
    fn constraints(&self) -> String {
        std::iter::once(format!("PRIMARY KEY({})", quoted(self.key.iter().copied())))
            .chain(self.parents.iter().map(|parent| {
                format!(
                    "FOREIGN KEY({}) REFERENCES \"{}\"({})",
                    quoted(parent.columns.iter().copied()),
                    parent.table,
                    quoted(parent.references.iter().copied())
                )
            }))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn create(&self) -> Result<String> {
        Ok(format!(
            "CREATE TABLE \"{}\"({}, {}) STRICT",
            self.name,
            self.column_lines()?.join(", "),
            self.constraints()
        ))
    }

    /// Checks that every key and foreign-key column is a declared column.
    fn validate(&self) -> Result<()> {
        let columns = self.columns()?;
        let declared = |name: &&str| columns.iter().any(|column| column.name == *name);
        for name in self
            .key
            .iter()
            .chain(self.parents.iter().flat_map(|parent| parent.columns))
        {
            ensure!(
                declared(name),
                "{} declares key column {name} it does not have",
                self.name
            );
        }
        Ok(())
    }
}

/// A derived schema object, replaced whenever its SQL differs.
pub(crate) struct Derived {
    pub(crate) kind: &'static str,
    pub(crate) name: &'static str,
    pub(crate) sql: &'static str,
}

/// The tables and derived objects of one database.
pub(crate) struct Schema {
    pub(crate) tables: &'static [RecordSpec],
    /// Groups of indexes and views, replaced in order.
    pub(crate) derived: &'static [&'static [Derived]],
}

/// How an existing table relates to this binary's declaration.
enum Plan {
    Create,
    Keep,
    AddColumns(Vec<String>),
}

fn plan(spec: &RecordSpec, stored: Option<(&str, &str)>) -> Result<Option<Plan>> {
    let Some((stored_columns, stored_constraints)) = stored else {
        return Ok(Some(Plan::Create));
    };
    let ours = spec.column_lines()?;
    let theirs = stored_columns
        .split('\n')
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    if stored_constraints != spec.constraints() {
        return Ok(None);
    }
    let shared = ours.len().min(theirs.len());
    if ours[..shared]
        .iter()
        .zip(&theirs[..shared])
        .any(|(a, b)| a != b)
    {
        return Ok(None);
    }
    let nullable = |line: &str| !line.contains(" NOT NULL");
    Ok(if ours.len() > theirs.len() {
        let added = ours[shared..].to_vec();
        added
            .iter()
            .all(|line| nullable(line))
            .then_some(Plan::AddColumns(added))
    } else if theirs[shared..].iter().all(|line| nullable(line)) {
        // Equal, or written by a newer binary that only added nullable columns.
        Some(Plan::Keep)
    } else {
        None
    })
}

/// An open run-history database.
pub(crate) struct RunStore {
    connection: Connection,
    _database: Database,
}

/// A store just opened, and where an incompatible earlier file was moved.
pub(crate) struct Opened {
    pub(crate) store: RunStore,
    pub(crate) moved_to: Option<PathBuf>,
}

impl Opened {
    /// Reports on stderr where an incompatible earlier file went.
    pub(crate) fn report_moved(&self, path: &Path) {
        if let Some(moved) = &self.moved_to {
            eprintln!(
                "rqlens: {} was not a compatible run history; moved it to {}",
                path.display(),
                moved.display()
            );
        }
    }
}

impl RunStore {
    /// Opens `path`, creating it, extending its schema in place, or moving an
    /// incompatible file aside and starting fresh.
    pub(crate) fn open(path: &Path, schema: &Schema) -> Result<Opened> {
        Self::open_moving_to(path, schema, &std::env::temp_dir())
    }

    /// [`Self::open`], moving an incompatible file into `temporary`.
    fn open_moving_to(path: &Path, schema: &Schema, temporary: &Path) -> Result<Opened> {
        for table in schema.tables {
            table.validate()?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        // Serialise checking, extending and moving the file across processes.
        let _guard = crate::util::lock_file(path)?;
        let mut moved_to = None;
        if path.exists() && !crate::store::is_sqlite_file(path) {
            moved_to = Some(move_aside(path, temporary)?);
        }
        if let Ok(store) = Self::compatible(path, schema)? {
            return Ok(Opened { store, moved_to });
        }
        let moved_to = Some(move_aside(path, temporary)?);
        match Self::compatible(path, schema)? {
            Ok(store) => Ok(Opened { store, moved_to }),
            Err(reason) => bail!("a fresh run history is incompatible with itself: {reason}"),
        }
    }

    /// Connects and prepares the schema; an incompatible file's connection
    /// is closed so the file can be moved.
    fn compatible(path: &Path, schema: &Schema) -> Result<std::result::Result<Self, String>> {
        let store = Self::connect(path)?;
        Ok(store.prepare(schema)?.map(|()| store))
    }

    fn connect(path: &Path) -> Result<Self> {
        let (database, connection) =
            crate::store::connect(path, Duration::from_secs(10), BUSY_TIMEOUT)?;
        let reset = format!(
            "move {0} with its {0}-wal and {0}-tshm files aside to start a new run history",
            path.display()
        );
        crate::store::log::bound_on_open(path, &connection, LOG_BOUND_BYTES, &reset)?;
        block_on(connection.execute("PRAGMA foreign_keys = ON", ()))
            .context("enabling foreign keys")?;
        Ok(Self {
            connection,
            _database: database,
        })
    }

    /// Creates or extends the schema.
    fn prepare(&self, schema: &Schema) -> Result<Compatible> {
        self.transaction(|store| {
            if let Err(reason) = store.claim()? {
                return Ok(Err(reason));
            }
            let mut plans = Vec::new();
            for table in schema.tables {
                let stored = store.stored_table(table.name)?;
                let Some(plan) = plan(table, stored.as_ref().map(|(c, k)| (&**c, &**k)))? else {
                    return Ok(Err(format!("table {} changed", table.name)));
                };
                plans.push((table, plan));
            }
            for (table, plan) in plans {
                store.apply(table, plan)?;
            }
            for object in schema.derived.iter().copied().flatten() {
                store.replace_derived(object)?;
            }
            Ok(Ok(()))
        })
    }

    /// Marks an empty file as a run history; refuses any other database.
    fn claim(&self) -> Result<Compatible> {
        let application_id = self.pragma("application_id")?;
        if application_id == APPLICATION_ID {
            return Ok(Ok(()));
        }
        if application_id != 0 || self.scalar_count("SELECT COUNT(*) FROM sqlite_schema")? > 0 {
            return Ok(Err("not an rqlens run history".into()));
        }
        self.execute(
            "CREATE TABLE schema_object(name TEXT PRIMARY KEY, kind TEXT NOT NULL, \
             columns TEXT NOT NULL, constraints TEXT NOT NULL, sql TEXT NOT NULL) STRICT",
            Vec::new(),
        )?;
        self.execute(
            &format!("PRAGMA application_id = {APPLICATION_ID}"),
            Vec::new(),
        )
        .map(Ok)
    }

    /// Creates or extends one table and records its declaration.
    fn apply(&self, table: &RecordSpec, plan: Plan) -> Result<()> {
        let statements = match plan {
            Plan::Keep => return Ok(()),
            Plan::Create => vec![table.create()?],
            Plan::AddColumns(columns) => columns
                .iter()
                .map(|column| format!("ALTER TABLE \"{}\" ADD COLUMN {column}", table.name))
                .collect(),
        };
        for statement in statements {
            self.execute(&statement, Vec::new())?;
        }
        self.record_object(
            table.name,
            "table",
            &table.column_lines()?.join("\n"),
            &table.constraints(),
            &table.create()?,
        )
    }

    fn stored_table(&self, name: &str) -> Result<Option<(String, String)>> {
        let rows = self.values(
            "SELECT columns, constraints FROM schema_object WHERE name = ?1 AND kind = 'table'",
            vec![Value::Text(name.into())],
        )?;
        Ok(match rows.first().map(Vec::as_slice) {
            Some([Value::Text(columns), Value::Text(constraints)]) => {
                Some((columns.clone(), constraints.clone()))
            }
            _ => None,
        })
    }

    fn record_object(
        &self,
        name: &str,
        kind: &str,
        columns: &str,
        constraints: &str,
        sql: &str,
    ) -> Result<()> {
        self.execute(
            "INSERT INTO schema_object(name, kind, columns, constraints, sql) VALUES(?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(name) DO UPDATE SET kind = excluded.kind, columns = excluded.columns, \
             constraints = excluded.constraints, sql = excluded.sql",
            [name, kind, columns, constraints, sql]
                .into_iter()
                .map(|text| Value::Text(text.into()))
                .collect(),
        )
    }

    fn replace_derived(&self, object: &Derived) -> Result<()> {
        let stored = self.values(
            "SELECT sql FROM schema_object WHERE name = ?1",
            vec![Value::Text(object.name.into())],
        )?;
        if matches!(stored.first().map(Vec::as_slice), Some([Value::Text(sql)]) if sql == object.sql)
        {
            return Ok(());
        }
        let kind = object.kind.to_ascii_uppercase();
        self.execute(
            &format!("DROP {kind} IF EXISTS \"{}\"", object.name),
            Vec::new(),
        )?;
        self.execute(object.sql, Vec::new())
            .with_context(|| format!("creating {} {}", object.kind, object.name))?;
        self.record_object(object.name, object.kind, "", "", object.sql)
    }

    fn pragma(&self, name: &str) -> Result<i64> {
        self.scalar_count(&format!("PRAGMA {name}"))
    }

    fn scalar_count(&self, sql: &str) -> Result<i64> {
        match self.values(sql, Vec::new())?.first().map(Vec::as_slice) {
            Some([Value::Integer(value)]) => Ok(*value),
            other => bail!("{sql} returned {other:?}"),
        }
    }

    /// Runs `work` in one immediate transaction, rolling back on error.
    pub(crate) fn transaction<T>(&self, work: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        block_on(self.connection.execute("BEGIN IMMEDIATE", ()))
            .context("starting run-history transaction")?;
        match work(self) {
            Ok(value) => {
                block_on(self.connection.execute("COMMIT", ()))
                    .context("committing run history")?;
                Ok(value)
            }
            Err(error) => {
                let _ = block_on(self.connection.execute("ROLLBACK", ()));
                Err(error)
            }
        }
    }

    /// Runs one statement with positional parameters.
    pub(crate) fn execute(&self, sql: &str, parameters: Vec<Value>) -> Result<()> {
        block_on(self.connection.execute(sql, parameters))
            .with_context(|| format!("run history: {sql}"))?;
        Ok(())
    }

    /// Rows of a query as raw values.
    pub(crate) fn values(&self, sql: &str, parameters: Vec<Value>) -> Result<Vec<Vec<Value>>> {
        query_values(&self.connection, sql, parameters)
            .map(|(_, rows)| rows)
            .with_context(|| format!("run history: {sql}"))
    }

    /// Inserts rows, or on a key conflict updates every column except
    /// `preserve`.
    pub(crate) fn upsert<T: Record>(&self, rows: &[T], preserve: &[&str]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let columns = traced_columns::<T>()?;
        let names = quoted(columns.iter().map(|column| column.name));
        let placeholders = placeholders(columns.len());
        let updates = columns
            .iter()
            .filter(|column| !T::KEY.contains(&column.name) && !preserve.contains(&column.name))
            .map(|column| format!("\"{0}\" = excluded.\"{0}\"", column.name))
            .collect::<Vec<_>>();
        let conflict = if updates.is_empty() {
            "DO NOTHING".to_string()
        } else {
            format!("DO UPDATE SET {}", updates.join(", "))
        };
        let sql = format!(
            "INSERT INTO \"{}\"({names}) VALUES({placeholders}) ON CONFLICT({}) {conflict}",
            T::NAME,
            quoted(T::KEY.iter().copied())
        );
        block_on(async {
            let mut statement = self.connection.prepare(&sql).await?;
            for row in rows {
                statement.execute(encode(row, columns)?).await?;
            }
            anyhow::Ok(())
        })
        .with_context(|| format!("writing {}", T::NAME))
    }

    /// Rows of `T` matching `filter` (a SQL condition), in key order.
    pub(crate) fn select<T: Record>(&self, filter: &str, parameters: Vec<Value>) -> Result<Vec<T>> {
        let columns = traced_columns::<T>()?;
        self.values(
            &format!(
                "SELECT {} FROM \"{}\" WHERE {filter} ORDER BY {}",
                quoted(columns.iter().map(|column| column.name)),
                T::NAME,
                quoted(T::KEY.iter().copied())
            ),
            parameters,
        )?
        .into_iter()
        .map(|values| crate::store::decode(values, columns))
        .collect()
    }

    /// Runs a read-only query; each row becomes a JSON object.
    pub(crate) fn query_json(&self, sql: &str) -> Result<Vec<serde_json::Value>> {
        crate::store::query_json(&self.connection, sql)
            .with_context(|| format!("querying run history: {sql}"))
    }
}

/// Moves a database and its sidecars into `temporary`, returning the moved
/// database's path.
fn move_aside(path: &Path, temporary: &Path) -> Result<PathBuf> {
    let directory = temporary.join("rqlens-runs");
    std::fs::create_dir_all(&directory)
        .with_context(|| format!("creating {}", directory.display()))?;
    let stamp = crate::clock::now().unix_timestamp_nanos();
    let destination = directory.join(format!("runs-{stamp}-{}.db", std::process::id()));
    for suffix in crate::store::DATABASE_FILE_SUFFIXES {
        let from = PathBuf::from(format!("{}{suffix}", path.display()));
        if !from.exists() {
            continue;
        }
        let to = PathBuf::from(format!("{}{suffix}", destination.display()));
        // The temporary folder is often another filesystem; copy when a
        // rename cannot cross it.
        if std::fs::rename(&from, &to).is_err() {
            std::fs::copy(&from, &to)
                .with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
            std::fs::remove_file(&from).with_context(|| format!("removing {}", from.display()))?;
        }
    }
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::{Derived, LOG_BOUND_BYTES, Opened, Parent, Record, RecordSpec, RunStore, Schema};
    use crate::store::log::log_bytes;
    use anyhow::{Context, Result};

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Parent1 {
        id: String,
        label: String,
    }
    impl Record for Parent1 {
        const NAME: &'static str = "parent";
        const KEY: &'static [&'static str] = &["id"];
    }

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Child1 {
        parent_id: String,
        ordinal: i64,
        value: f64,
    }
    impl Record for Child1 {
        const NAME: &'static str = "child";
        const KEY: &'static [&'static str] = &["parent_id", "ordinal"];
        const PARENTS: &'static [Parent] = &[Parent {
            columns: &["parent_id"],
            table: "parent",
            references: &["id"],
        }];
    }

    /// `Child1` plus one nullable column: an additive change.
    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Child2 {
        parent_id: String,
        ordinal: i64,
        value: f64,
        note: Option<String>,
    }
    impl Record for Child2 {
        const NAME: &'static str = "child";
        const KEY: &'static [&'static str] = &["parent_id", "ordinal"];
        const PARENTS: &'static [Parent] = Child1::PARENTS;
    }

    /// `Child1` with a column's type changed: not additive.
    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Child3 {
        parent_id: String,
        ordinal: i64,
        value: String,
    }
    impl Record for Child3 {
        const NAME: &'static str = "child";
        const KEY: &'static [&'static str] = &["parent_id", "ordinal"];
        const PARENTS: &'static [Parent] = Child1::PARENTS;
    }

    const VIEW: Derived = Derived {
        kind: "view",
        name: "child_total",
        sql: "CREATE VIEW child_total AS SELECT parent_id, SUM(value) AS total FROM child GROUP BY parent_id",
    };
    const V1: Schema = Schema {
        tables: &[RecordSpec::of::<Parent1>(), RecordSpec::of::<Child1>()],
        derived: &[&[VIEW]],
    };
    const V2: Schema = Schema {
        tables: &[RecordSpec::of::<Parent1>(), RecordSpec::of::<Child2>()],
        derived: &[&[VIEW]],
    };
    const V3: Schema = Schema {
        tables: &[RecordSpec::of::<Parent1>(), RecordSpec::of::<Child3>()],
        derived: &[],
    };

    fn parent() -> Parent1 {
        Parent1 {
            id: "p".into(),
            label: "first".into(),
        }
    }

    #[test]
    fn declared_keys_are_enforced_and_upserts_preserve_named_columns() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let Opened { store, moved_to } = RunStore::open(&directory.path().join("runs.db"), &V1)?;
        assert!(moved_to.is_none());
        let orphan = Child1 {
            parent_id: "missing".into(),
            ordinal: 0,
            value: 1.0,
        };
        assert!(store.upsert(&[orphan], &[]).is_err(), "foreign keys hold");
        store.upsert(&[parent()], &[])?;
        let renamed = Parent1 {
            label: "second".into(),
            ..parent()
        };
        store.upsert(std::slice::from_ref(&renamed), &["label"])?;
        assert_eq!(
            store.select::<Parent1>("1 = 1", Vec::new())?,
            vec![parent()]
        );
        store.upsert(std::slice::from_ref(&renamed), &[])?;
        assert_eq!(store.select::<Parent1>("1 = 1", Vec::new())?, vec![renamed]);
        Ok(())
    }

    #[test]
    fn additive_changes_apply_in_place_in_either_direction() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("runs.db");
        let row = Child1 {
            parent_id: "p".into(),
            ordinal: 0,
            value: 2.5,
        };
        {
            let store = RunStore::open(&path, &V1)?.store;
            store.upsert(&[parent()], &[])?;
            store.upsert(std::slice::from_ref(&row), &[])?;
        }
        let newer = RunStore::open(&path, &V2)?;
        assert!(newer.moved_to.is_none());
        let rows = newer.store.select::<Child2>("1 = 1", Vec::new())?;
        assert_eq!(rows[0].note, None);
        assert_eq!(rows[0].value, 2.5);
        drop(newer);
        // An older binary keeps writing a database a newer one extended.
        let older = RunStore::open(&path, &V1)?;
        assert!(older.moved_to.is_none());
        older.store.upsert(&[Child1 { ordinal: 1, ..row }], &[])?;
        assert_eq!(
            older.store.query_json("SELECT total FROM child_total")?[0]["total"],
            5.0
        );
        Ok(())
    }

    #[test]
    fn incompatible_changes_and_foreign_files_move_aside() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("runs.db");
        let temporary = directory.path().join("tmp");
        std::fs::write(&path, b"not a database")?;
        let first = RunStore::open_moving_to(&path, &V1, &temporary)?;
        let moved = first
            .moved_to
            .clone()
            .context("a non-database file is moved aside")?;
        assert!(moved.starts_with(&temporary));
        assert_eq!(std::fs::read(&moved)?, b"not a database");
        first.store.upsert(&[parent()], &[])?;
        drop(first);
        let changed = RunStore::open_moving_to(&path, &V3, &temporary)?;
        let moved = changed
            .moved_to
            .clone()
            .context("a changed column type moves the file")?;
        assert!(
            changed
                .store
                .select::<Parent1>("1 = 1", Vec::new())?
                .is_empty()
        );
        let kept = RunStore::open(&moved, &V1)?.store;
        assert_eq!(kept.select::<Parent1>("1 = 1", Vec::new())?, vec![parent()]);
        Ok(())
    }

    #[test]
    fn a_log_past_its_bound_is_truncated_on_open() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("runs.db");
        let mut sizes = Vec::new();
        // Each round is a new process that commits once, appending.
        for round in 0..2 {
            let store = RunStore::open(&path, &V1)?.store;
            let rows = (0..25)
                .map(|index| Parent1 {
                    id: format!("{round} {index}"),
                    label: "x".repeat(1 << 20),
                })
                .collect::<Vec<_>>();
            store.transaction(|store| store.upsert(&rows, &[]))?;
            sizes.push(log_bytes(&path));
        }
        assert!(
            sizes[0] < LOG_BOUND_BYTES && sizes[1] > LOG_BOUND_BYTES,
            "{sizes:?}"
        );
        let store = RunStore::open(&path, &V1)?.store;
        assert!(log_bytes(&path) <= 32, "only a header is left: {sizes:?}");
        assert_eq!(store.select::<Parent1>("1 = 1", Vec::new())?.len(), 50);
        Ok(())
    }
}
