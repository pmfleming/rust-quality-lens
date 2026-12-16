//! Embedded Turso evidence store: one `lens.db` of typed, STRICT tables.
//!
//! A table is an ordinary `#[derive(Serialize, Deserialize)]` row struct with
//! a one-line [`Table`] impl naming it; its columns and their types are traced
//! from the struct itself. Every row carries the `tool` that produced it, so
//! publishing a tool replaces exactly that tool's rows inside one
//! transaction. `tool_table` lists the tables each tool has rows in, so
//! that replacing them touches no other table and no table needs an index
//! on `tool`. The database holds current evidence only: there is no
//! history, no migration and no compatibility with other schema versions. A
//! file whose schema differs from this binary is deleted and recreated.
use anyhow::{Context, Result};
use futures_lite::future::block_on;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use turso::{Builder, Connection, Database, IoBackend, Value};

mod columns;
mod occupancy;
pub(crate) use columns::{ColumnSpec, Kind, columns as traced_columns, decode, encode};

/// File name of the evidence database inside the configured output directory.
pub(crate) const FILE_NAME: &str = "lens.db";
const APPLICATION_ID: i64 = 0x5251_4c4e; // "RQLN"
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a writer waits for another process's measurement to commit.
const WRITE_TIMEOUT: Duration = Duration::from_secs(3600);

/// Set for child processes while this process holds a write transaction, so
/// a nested rqlens (for example inside the measured project's own tests)
/// fails fast instead of waiting on the lock its parent holds.
pub(crate) const ACTIVE_STORE_ENV: &str = "RQLENS_ACTIVE_STORE";
static WRITING: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The store this process is writing, if any.
pub(crate) fn writing() -> Option<PathBuf> {
    WRITING.lock().ok()?.clone()
}

/// Marks this process as writing `path` until dropped.
struct Writing;

impl Writing {
    fn begin(path: &Path) -> Result<Self> {
        anyhow::ensure!(
            std::env::var_os(ACTIVE_STORE_ENV).is_none_or(|active| Path::new(&active) != path),
            "{} is being written by the rqlens run that started this process; use another output_dir",
            path.display()
        );
        if let Ok(mut writing) = WRITING.lock() {
            *writing = Some(path.to_path_buf());
        }
        Ok(Self)
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if let Ok(mut writing) = WRITING.lock() {
            *writing = None;
        }
    }
}

/// A row struct stored as one STRICT table.
pub(crate) trait Table: Serialize + DeserializeOwned + 'static {
    const NAME: &'static str;

    /// This row as JSON keyed by column name.
    fn json(&self) -> serde_json::Value {
        columns::flat_json(self)
    }
}

/// Name and traced columns of one registered table.
pub(crate) struct TableSpec {
    pub(crate) name: &'static str,
    columns: fn() -> Result<&'static [ColumnSpec]>,
}

impl TableSpec {
    pub(crate) const fn of<T: Table>() -> Self {
        Self {
            name: T::NAME,
            columns: columns::columns::<T>,
        }
    }

    fn ddl(&self) -> Result<String> {
        let columns =
            (self.columns)().with_context(|| format!("tracing columns of {}", self.name))?;
        let columns = std::iter::once("tool TEXT NOT NULL".to_string())
            .chain(columns.iter().map(column_ddl))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(format!(
            "CREATE TABLE \"{0}\"({columns}) STRICT;",
            self.name
        ))
    }
}

/// One column's definition: its storage class, nullability and, for booleans,
/// the 0-or-1 check.
pub(crate) fn column_ddl(column: &ColumnSpec) -> String {
    let (sql, check) = match column.kind {
        Kind::Text => ("TEXT", None),
        Kind::Integer => ("INTEGER", None),
        Kind::Real => ("REAL", None),
        Kind::Bool => (
            "INTEGER",
            Some(format!("CHECK(\"{0}\" IN (0, 1))", column.name)),
        ),
    };
    let null = if column.nullable { "" } else { " NOT NULL" };
    let check = check.map(|check| format!(" {check}")).unwrap_or_default();
    format!("\"{}\" {sql}{null}{check}", column.name)
}

/// The complete schema of this binary.
pub(crate) fn schema() -> Result<String> {
    Ok(crate::schema::TABLES
        .iter()
        .map(TableSpec::ddl)
        .chain(std::iter::once(Ok(occupancy::DDL.to_string())))
        .collect::<Result<Vec<_>>>()?
        .join("\n"))
}

/// Schema identity: any change to a declaration produces a different version,
/// so an older or newer database is recreated rather than migrated.
fn schema_version() -> Result<i64> {
    let digest = crate::util::stable_hash(&schema()?);
    Ok(i64::from_str_radix(&digest[..7], 16).unwrap_or(1))
}

/// An open evidence database.
pub(crate) struct Store {
    connection: Connection,
    _database: Database,
    path: PathBuf,
}

impl Store {
    /// Opens the store in `output_dir` and runs `write` in one transaction of
    /// it. Returns the store's path.
    pub(crate) fn write_in(
        output_dir: &Path,
        write: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<PathBuf> {
        let store = Self::open(output_dir)?;
        store.transaction(write)?;
        Ok(store.path.clone())
    }

    /// Opens `lens.db` in `output_dir`, creating it, or recreating it when the
    /// file is not a current-schema RQL database.
    pub(crate) fn open(output_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(output_dir)
            .with_context(|| format!("creating {}", output_dir.display()))?;
        let path = output_dir.join(FILE_NAME);
        // Serialise checking, recreating and initialising the file across
        // processes, so one process never deletes a database another is creating.
        let _guard = crate::util::lock_file(&path)?;
        if path.exists() && !Self::is_current(&path) {
            remove_database(&path)?;
        }
        let store = Self::connect(&path)?;
        if store.pragma("application_id")? != APPLICATION_ID {
            store.create()?;
        }
        Ok(store)
    }

    /// Path of the database file.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn is_current(path: &Path) -> bool {
        is_sqlite_file(path)
            && Self::connect(path).is_ok_and(|store| {
                store.pragma("application_id").ok() == Some(APPLICATION_ID)
                    && store.pragma("user_version").ok() == schema_version().ok()
            })
    }

    fn connect(path: &Path) -> Result<Self> {
        let (database, connection) = connect(path, OPEN_TIMEOUT, WRITE_TIMEOUT)?;
        Ok(Self {
            connection,
            _database: database,
            path: path.to_path_buf(),
        })
    }

    fn create(&self) -> Result<()> {
        block_on(self.connection.execute_batch(format!(
            "BEGIN IMMEDIATE;\n{}\nPRAGMA application_id={APPLICATION_ID};\nPRAGMA user_version={};\nCOMMIT;",
            schema()?,
            schema_version()?
        )))
        .context("creating evidence schema")
    }

    fn pragma(&self, name: &str) -> Result<i64> {
        block_on(async {
            let mut rows = self.connection.query(format!("PRAGMA {name}"), ()).await?;
            let row = rows.next().await?.context("pragma returned no row")?;
            anyhow::Ok(row.get::<i64>(0)?)
        })
    }

    /// Runs `write` in one immediate transaction; any error rolls back every
    /// change, so readers keep the previous evidence.
    pub(crate) fn transaction<T>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let _writing = Writing::begin(&self.path)?;
        let transaction = Transaction::begin(&self.connection, "evidence")?;
        match write(&transaction) {
            Ok(value) => {
                let committing = crate::runs::phase("evidence-commit");
                block_on(self.connection.execute("COMMIT", ())).context("committing evidence")?;
                drop(committing);
                crate::runs::committed(transaction.id);
                Ok(value)
            }
            Err(error) => {
                crate::runs::discarded(transaction.id);
                block_on(self.connection.execute("ROLLBACK", ()))
                    .context("rolling back evidence after a failed write")?;
                Err(error)
            }
        }
    }

    /// Runs `work` in a transaction that is always rolled back, for in-process
    /// measurement that must not replace published evidence.
    #[cfg(test)]
    pub(crate) fn scratch<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let _writing = Writing::begin(&self.path)?;
        let transaction = Transaction::begin(&self.connection, "scratch")?;
        let result = work(&transaction);
        crate::runs::discarded(transaction.id);
        block_on(self.connection.execute("ROLLBACK", ())).context("discarding scratch evidence")?;
        result
    }

    /// All rows of `T` written by `tool`, in insertion order.
    pub(crate) fn rows<T: Table>(&self, tool: &str) -> Result<Vec<T>> {
        select(&self.connection, Some(tool))
    }

    /// Runs `read` as one read of current evidence; run history sums them
    /// into its `evidence-read` phase.
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let _reading = crate::runs::summed_phase("evidence-read");
        read(self)
    }

    /// Runs a read-only SQL query; each row becomes a JSON object keyed by
    /// column name, for `rqlens query` and tests.
    pub(crate) fn query_json(&self, sql: &str) -> Result<Vec<serde_json::Value>> {
        query_json(&self.connection, sql).with_context(|| format!("querying evidence: {sql}"))
    }

    /// Every row of `T` with its producing tool, in insertion order.
    pub(crate) fn all_rows_with_tool<T: Table>(&self) -> Result<Vec<(String, T)>> {
        let spec = columns::columns::<T>()?;
        let sql = format!(
            "SELECT tool, {} FROM \"{}\" ORDER BY rowid",
            column_list(spec),
            T::NAME
        );
        let (_, rows) = query_values(&self.connection, &sql, ())
            .with_context(|| format!("reading {}", T::NAME))?;
        rows.into_iter()
            .map(|mut values| {
                let Value::Text(tool) = values.remove(0) else {
                    anyhow::bail!("{} row without a producing tool", T::NAME);
                };
                Ok((tool, columns::decode(values, spec)?))
            })
            .collect()
    }
}

/// Runs `sql` with the connection switched to read-only; each row becomes a
/// JSON object keyed by column name. A BLOB is reported as its length.
pub(crate) fn query_json(connection: &Connection, sql: &str) -> Result<Vec<serde_json::Value>> {
    block_on(async {
        connection.execute("PRAGMA query_only = 1", ()).await?;
        let result = collect_json(connection, sql).await;
        connection.execute("PRAGMA query_only = 0", ()).await?;
        result
    })
}

async fn collect_json(connection: &Connection, sql: &str) -> Result<Vec<serde_json::Value>> {
    let mut rows = connection.query(sql, ()).await?;
    let names = rows.column_names();
    let mut output = Vec::new();
    while let Some(row) = rows.next().await? {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_value(index)? {
                Value::Null => serde_json::Value::Null,
                Value::Integer(number) => number.into(),
                Value::Real(number) => number.into(),
                Value::Text(text) => text.into(),
                Value::Blob(bytes) => bytes.len().into(),
            };
            object.insert(name.clone(), value);
        }
        output.push(serde_json::Value::Object(object));
    }
    Ok(output)
}

/// Write access inside [`Store::transaction`].
pub(crate) struct Transaction<'a> {
    connection: &'a Connection,
    /// Unique within the process, so run history can tell which
    /// transaction committed.
    id: u64,
    /// Per tool: rows inserted and a running digest of their values.
    digests: std::cell::RefCell<std::collections::BTreeMap<String, (i64, u64)>>,
    /// Which tables hold which tool's rows.
    occupancy: occupancy::Occupancy,
    /// The tools whose rows were read since [`Self::take_reads`].
    reads: std::cell::RefCell<std::collections::BTreeSet<String>>,
}

/// Wall-clock and duration columns: they describe execution, so they are
/// left out of row digests (`contracts/determinism.md`).
const VOLATILE_COLUMNS: [&str; 3] = ["measured_at", "generated_at", "duration_ms"];

impl<'a> Transaction<'a> {
    fn begin(connection: &'a Connection, purpose: &str) -> Result<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        // Another process's measurement can hold the write lock for minutes.
        let waiting = crate::runs::phase("evidence-lock-wait");
        block_on(connection.execute("BEGIN IMMEDIATE", ()))
            .with_context(|| format!("starting {purpose} transaction"))?;
        drop(waiting);
        Ok(Self {
            connection,
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            digests: Default::default(),
            occupancy: Default::default(),
            reads: Default::default(),
        })
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Rows `tool` inserted in this transaction and their digest, in
    /// insertion order and without volatile columns.
    pub(crate) fn digest(&self, tool: &str) -> (i64, String) {
        let (rows, hash) = self
            .digests
            .borrow()
            .get(tool)
            .copied()
            .unwrap_or((0, crate::util::FNV_SEED));
        (rows, format!("{hash:016x}"))
    }

    /// Runs a query inside the transaction: column names and raw values.
    pub(crate) fn query(&self, sql: &str, parameters: Vec<Value>) -> Result<QueryRows> {
        query_values(self.connection, sql, parameters)
            .with_context(|| format!("querying evidence: {sql}"))
    }

    fn fold_digest(&self, tool: &str, table: &str, spec: &[ColumnSpec], values: &[Value]) {
        use crate::util::fnv1a;
        let mut digests = self.digests.borrow_mut();
        let (rows, hash) = digests
            .entry(tool.to_string())
            .or_insert((0, crate::util::FNV_SEED));
        *rows += 1;
        *hash = fnv1a(*hash, table.as_bytes());
        for (column, value) in spec.iter().zip(values) {
            if VOLATILE_COLUMNS.contains(&column.name) {
                continue;
            }
            *hash = match value {
                Value::Null => fnv1a(*hash, b"\x00"),
                Value::Integer(number) => fnv1a(fnv1a(*hash, b"\x01"), &number.to_le_bytes()),
                Value::Real(number) => fnv1a(fnv1a(*hash, b"\x02"), &number.to_le_bytes()),
                Value::Text(text) => fnv1a(fnv1a(*hash, b"\x03"), text.as_bytes()),
                Value::Blob(bytes) => fnv1a(fnv1a(*hash, b"\x04"), bytes),
            };
            *hash = fnv1a(*hash, b"\x1f");
        }
    }
    /// Deletes every row `tool` previously published, in every table; its
    /// digest restarts from no rows.
    pub(crate) fn clear(&self, tool: &str) -> Result<()> {
        self.occupancy.clear(self.connection, tool)?;
        let restarted = (0, crate::util::FNV_SEED);
        self.digests
            .borrow_mut()
            .insert(tool.to_string(), restarted);
        Ok(())
    }

    /// Whether `tool`'s rows were cleared or inserted in this transaction,
    /// so that [`Self::digest`] describes all of them.
    pub(crate) fn replaced(&self, tool: &str) -> bool {
        self.digests.borrow().contains_key(tool)
    }

    /// Whether `tool` has rows in any table.
    pub(crate) fn holds(&self, tool: &str) -> Result<bool> {
        self.occupancy.holds(self.connection, tool)
    }

    /// Reads rows inside the transaction, seeing writes made so far.
    pub(crate) fn rows<T: Table>(&self, tool: &str) -> Result<Vec<T>> {
        self.reads.borrow_mut().insert(tool.to_string());
        select(self.connection, Some(tool))
    }

    /// Reads rows inside the transaction without logging the read: for rows
    /// no tool's evidence is produced from, such as a stored test observation
    /// or the slow tier's flaky-test count deciding whether to use one.
    pub(crate) fn unlogged_rows<T: Table>(&self, tool: &str) -> Result<Vec<T>> {
        select(self.connection, Some(tool))
    }

    /// The tools whose rows [`Self::rows`] read since the last call.
    pub(crate) fn take_reads(&self) -> std::collections::BTreeSet<String> {
        self.reads.take()
    }

    /// Inserts rows attributed to `tool`.
    pub(crate) fn insert<T: Table>(&self, tool: &str, rows: &[T]) -> Result<()> {
        self.insert_rows(tool, rows, true)
    }

    /// Inserts rows attributed to `tool` that its digest leaves out: what
    /// its evidence was produced from, not the evidence itself.
    pub(crate) fn insert_provenance<T: Table>(&self, tool: &str, rows: &[T]) -> Result<()> {
        self.insert_rows(tool, rows, false)
    }

    fn insert_rows<T: Table>(&self, tool: &str, rows: &[T], digested: bool) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.occupancy.record(self.connection, tool, T::NAME)?;
        let spec = columns::columns::<T>()?;
        let columns = format!("tool, {}", column_list(spec));
        let placeholders = placeholders(spec.len() + 1);
        block_on(async {
            let mut statement = self
                .connection
                .prepare(format!(
                    "INSERT INTO \"{}\"({columns}) VALUES({placeholders})",
                    T::NAME
                ))
                .await?;
            for row in rows {
                let mut values = vec![Value::Text(tool.to_string())];
                values.extend(columns::encode(row, spec)?);
                if digested {
                    self.fold_digest(tool, T::NAME, spec, &values[1..]);
                }
                statement.execute(values).await?;
            }
            anyhow::Ok(())
        })
        .with_context(|| format!("inserting {} rows for {tool}", T::NAME))
    }
}

/// Double-quoted identifiers, comma-separated.
pub(crate) fn quoted<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    names
        .into_iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn column_list(spec: &[ColumnSpec]) -> String {
    quoted(spec.iter().map(|column| column.name))
}

/// `?1, ?2, ...` for `count` positional parameters.
pub(crate) fn placeholders(count: usize) -> String {
    (1..=count)
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A query's column names and raw rows.
pub(crate) type QueryRows = (Vec<String>, Vec<Vec<Value>>);

/// Points a query that named an unknown table or column at where the
/// schema is listed; other errors pass through unchanged.
pub(crate) fn hint_unknown_names(error: anyhow::Error, hint: &str) -> anyhow::Error {
    let text = format!("{error:#}");
    if text.contains("no such table") || text.contains("no such column") {
        error.context(format!("unknown table or column; {hint}"))
    } else {
        error
    }
}

/// Runs `sql` with positional parameters, collecting every row.
pub(crate) fn query_values(
    connection: &Connection,
    sql: &str,
    parameters: impl turso::IntoParams,
) -> Result<QueryRows> {
    block_on(async {
        let mut rows = connection.query(sql, parameters).await?;
        let names = rows.column_names();
        let mut output = Vec::new();
        while let Some(row) = rows.next().await? {
            output.push(
                (0..names.len())
                    .map(|index| row.get_value(index))
                    .collect::<turso::Result<Vec<_>>>()?,
            );
        }
        anyhow::Ok((names, output))
    })
}

fn select<T: Table>(connection: &Connection, tool: Option<&str>) -> Result<Vec<T>> {
    let spec = columns::columns::<T>()?;
    let filter = if tool.is_some() {
        " WHERE tool = ?1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {} FROM \"{}\"{filter} ORDER BY rowid",
        column_list(spec),
        T::NAME
    );
    let parameters = tool
        .map(|tool| Value::Text(tool.into()))
        .into_iter()
        .collect::<Vec<_>>();
    let (_, rows) = query_values(connection, &sql, parameters)
        .with_context(|| format!("reading {}", T::NAME))?;
    rows.into_iter()
        .map(|values| columns::decode(values, spec))
        .collect()
}

/// Opens a Turso database file shared with other processes through
/// multiprocess WAL. Turso briefly holds an exclusive lock while another
/// process opens the file, so failed opens are retried until `open_timeout`.
pub(crate) fn connect(
    path: &Path,
    open_timeout: Duration,
    busy_timeout: Duration,
) -> Result<(Database, Connection)> {
    let name = path.to_str().context("database path must be UTF-8")?;
    let deadline = Instant::now() + open_timeout;
    loop {
        let attempt = block_on(async {
            let database = Builder::new_local(name)
                .with_io(IoBackend::Default)
                .experimental_multiprocess_wal(cfg!(unix))
                .build()
                .await?;
            let connection = database.connect()?;
            connection.busy_timeout(busy_timeout)?;
            anyhow::Ok((database, connection))
        });
        match attempt {
            Ok(opened) => return Ok(opened),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                return Err(error).with_context(|| format!("opening {}", path.display()));
            }
        }
    }
}

/// Every file Turso keeps beside a database: the database itself, then its
/// WAL and coordination sidecars.
pub(crate) const DATABASE_FILE_SUFFIXES: [&str; 5] = ["", "-wal", "-shm", "-tshm", "-log"];

/// Whether `path` starts with the SQLite file header.
pub(crate) fn is_sqlite_file(path: &Path) -> bool {
    let mut header = [0_u8; 16];
    std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header))
        .is_ok_and(|()| &header == b"SQLite format 3\0")
}

fn remove_database(path: &Path) -> Result<()> {
    for suffix in DATABASE_FILE_SUFFIXES {
        let file = PathBuf::from(format!("{}{suffix}", path.display()));
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("removing {}", file.display()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{APPLICATION_ID, FILE_NAME, Store, Table, TableSpec, schema, schema_version};
    use anyhow::Result;
    use futures_lite::future::block_on;

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Probe {
        name: String,
        count: usize,
        score: Option<f64>,
        flag: bool,
    }

    impl Table for Probe {
        const NAME: &'static str = "probe_rows";
    }

    #[test]
    fn typed_tables_enforce_schema_and_roll_back_failed_publications() -> Result<()> {
        let ddl = TableSpec::of::<Probe>().ddl()?;
        assert!(ddl.contains("CREATE TABLE \"probe_rows\"(tool TEXT NOT NULL, \"name\" TEXT NOT NULL, \"count\" INTEGER NOT NULL, \"score\" REAL, \"flag\" INTEGER NOT NULL CHECK(\"flag\" IN (0, 1))) STRICT;"));
        assert!(
            !ddl.contains("CREATE INDEX"),
            "clearing needs no tool index"
        );
        assert!(schema().is_ok(), "every registered table traces");
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path())?;
        let probe = |name: &str, count| Probe {
            name: name.into(),
            count,
            score: (count % 2 == 0).then_some(count as f64 / 2.0),
            flag: count > 1,
        };
        // Probe is not registered in the production schema; create it here.
        block_on(store.connection.execute_batch(ddl))?;
        store.transaction(|tx| {
            tx.insert("a", &[probe("x", 1), probe("y", 2)])?;
            tx.insert("b", &[probe("z", 3)])
        })?;
        assert_eq!(
            store.rows::<Probe>("a")?,
            vec![probe("x", 1), probe("y", 2)]
        );
        let failed = store.transaction::<()>(|tx| {
            block_on(
                tx.connection
                    .execute("DELETE FROM probe_rows WHERE tool = 'a'", ()),
            )?;
            tx.insert("a", &[probe("w", 4)])?;
            anyhow::bail!("producer failed")
        });
        assert!(failed.is_err());
        assert_eq!(
            store.rows::<Probe>("a")?.len(),
            2,
            "rollback keeps evidence"
        );
        assert_eq!(store.rows::<Probe>("b")?.len(), 1);
        let rows =
            store.query_json("SELECT name, count, score FROM probe_rows WHERE tool = 'a'")?;
        assert_eq!(
            rows[1],
            serde_json::json!({"name": "y", "count": 2, "score": 1.0})
        );
        assert!(
            store.query_json("DELETE FROM probe_rows").is_err(),
            "queries are read-only"
        );
        assert_eq!(store.rows::<Probe>("a")?.len(), 2);
        Ok(())
    }

    #[test]
    fn databases_from_other_schemas_or_formats_are_recreated() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        std::fs::write(&path, b"not a database")?;
        let store = Store::open(directory.path())?;
        assert_eq!(store.pragma("user_version")?, schema_version()?);
        block_on(store.connection.execute("PRAGMA user_version=1", ()))?;
        drop(store);
        let reopened = Store::open(directory.path())?;
        assert_eq!(reopened.pragma("user_version")?, schema_version()?);
        assert_eq!(reopened.pragma("application_id")?, APPLICATION_ID);
        Ok(())
    }

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Stamped {
        name: String,
        measured_at: String,
    }

    impl Table for Stamped {
        const NAME: &'static str = "stamped_rows";
    }

    #[test]
    fn row_digests_ignore_wall_clock_and_follow_values_per_tool() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path())?;
        block_on(
            store
                .connection
                .execute_batch(TableSpec::of::<Stamped>().ddl()?),
        )?;
        let row = |name: &str, at: &str| Stamped {
            name: name.into(),
            measured_at: at.into(),
        };
        let digest = |rows: &[Stamped]| {
            store.scratch(|tx| {
                tx.insert("a", rows)?;
                tx.insert("b", &[row("other", "t")])?;
                Ok((tx.digest("a"), tx.digest("missing").0))
            })
        };
        let (first, untouched) = digest(&[row("x", "monday"), row("y", "monday")])?;
        assert_eq!(first.0, 2);
        assert_eq!(untouched, 0);
        let (later, _) = digest(&[row("x", "tuesday"), row("y", "tuesday")])?;
        assert_eq!(later, first, "measured_at is wall-clock provenance");
        let (changed, _) = digest(&[row("x", "monday"), row("z", "monday")])?;
        assert_ne!(changed.1, first.1);
        let (reordered, _) = digest(&[row("y", "monday"), row("x", "monday")])?;
        assert_ne!(reordered.1, first.1, "row order is part of the evidence");
        Ok(())
    }
}
