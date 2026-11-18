//! Embedded Turso evidence store: one `lens.db` of typed, STRICT tables.
//!
//! Every table is declared once with [`table!`], which yields the row struct,
//! its column list and typed encoding. Every row carries the `tool` that
//! produced it, so publishing a tool replaces exactly that tool's rows inside
//! one transaction. The database holds current evidence only: there is no
//! history, no migration and no compatibility with other schema versions. A
//! file whose schema differs from this binary is deleted and recreated.
use anyhow::{Context, Result, bail, ensure};
use futures_lite::future::block_on;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use turso::{Builder, Connection, Database, IoBackend, Value};

/// File name of the evidence database inside the configured output directory.
pub(crate) const FILE_NAME: &str = "lens.db";
const APPLICATION_ID: i64 = 0x5251_4c4e; // "RQLN"
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// Storage class of a column. Booleans are integers constrained to 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Integer,
    Real,
    Bool,
}

/// A Rust value that maps to exactly one typed SQL column.
pub(crate) trait Column: Sized {
    const KIND: Kind;
    const NULLABLE: bool = false;
    fn to_sql(&self) -> Value;
    fn from_sql(value: Value) -> Result<Self>;
}

impl Column for String {
    const KIND: Kind = Kind::Text;
    fn to_sql(&self) -> Value {
        Value::Text(self.clone())
    }
    fn from_sql(value: Value) -> Result<Self> {
        match value {
            Value::Text(text) => Ok(text),
            other => bail!("expected TEXT, found {other:?}"),
        }
    }
}

impl Column for i64 {
    const KIND: Kind = Kind::Integer;
    fn to_sql(&self) -> Value {
        Value::Integer(*self)
    }
    fn from_sql(value: Value) -> Result<Self> {
        match value {
            Value::Integer(number) => Ok(number),
            other => bail!("expected INTEGER, found {other:?}"),
        }
    }
}

impl Column for u64 {
    const KIND: Kind = Kind::Integer;
    fn to_sql(&self) -> Value {
        // Counts beyond i64::MAX are not representable; saturate rather than wrap.
        Value::Integer(i64::try_from(*self).unwrap_or(i64::MAX))
    }
    fn from_sql(value: Value) -> Result<Self> {
        Ok(u64::try_from(i64::from_sql(value)?)?)
    }
}

impl Column for usize {
    const KIND: Kind = Kind::Integer;
    fn to_sql(&self) -> Value {
        Value::Integer(i64::try_from(*self).unwrap_or(i64::MAX))
    }
    fn from_sql(value: Value) -> Result<Self> {
        Ok(usize::try_from(i64::from_sql(value)?)?)
    }
}

impl Column for f64 {
    const KIND: Kind = Kind::Real;
    fn to_sql(&self) -> Value {
        Value::Real(*self)
    }
    fn from_sql(value: Value) -> Result<Self> {
        match value {
            Value::Real(number) => Ok(number),
            // SQLite may return integral REAL values as INTEGER.
            Value::Integer(number) => Ok(number as f64),
            other => bail!("expected REAL, found {other:?}"),
        }
    }
}

impl Column for bool {
    const KIND: Kind = Kind::Bool;
    fn to_sql(&self) -> Value {
        Value::Integer(i64::from(*self))
    }
    fn from_sql(value: Value) -> Result<Self> {
        match i64::from_sql(value)? {
            0 => Ok(false),
            1 => Ok(true),
            other => bail!("expected boolean 0 or 1, found {other}"),
        }
    }
}

impl<T: Column> Column for Option<T> {
    const KIND: Kind = T::KIND;
    const NULLABLE: bool = true;
    fn to_sql(&self) -> Value {
        self.as_ref().map_or(Value::Null, Column::to_sql)
    }
    fn from_sql(value: Value) -> Result<Self> {
        match value {
            Value::Null => Ok(None),
            value => T::from_sql(value).map(Some),
        }
    }
}

/// One declared column of a table.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColumnSpec {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    pub(crate) nullable: bool,
}

/// A typed table. Implemented by [`table!`]; not written by hand.
pub(crate) trait Table: Sized {
    const NAME: &'static str;
    const COLUMNS: &'static [ColumnSpec];
    fn values(&self) -> Vec<Value>;
    fn decode(values: &mut std::vec::IntoIter<Value>) -> Result<Self>;
}

/// Declares a row struct and its STRICT table in one place.
macro_rules! table {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident in $table:literal {
            $($(#[$field_meta:meta])* $field:ident : $ty:ty),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, serde::Serialize)]
        $vis struct $name {
            $($(#[$field_meta])* pub(crate) $field: $ty),*
        }

        impl $crate::store::Table for $name {
            const NAME: &'static str = $table;
            const COLUMNS: &'static [$crate::store::ColumnSpec] = &[$(
                $crate::store::ColumnSpec {
                    name: stringify!($field),
                    kind: <$ty as $crate::store::Column>::KIND,
                    nullable: <$ty as $crate::store::Column>::NULLABLE,
                }
            ),*];

            fn values(&self) -> Vec<turso::Value> {
                vec![$($crate::store::Column::to_sql(&self.$field)),*]
            }

            fn decode(values: &mut std::vec::IntoIter<turso::Value>) -> anyhow::Result<Self> {
                Ok(Self {$(
                    $field: $crate::store::Column::from_sql(values.next().ok_or_else(|| {
                        anyhow::anyhow!("{} is missing column {}", $table, stringify!($field))
                    })?)?
                ),*})
            }
        }
    };
}
pub(crate) use table;

/// Name and columns of one registered table, used to build the schema.
pub(crate) struct TableSpec {
    pub(crate) name: &'static str,
    pub(crate) columns: &'static [ColumnSpec],
}

impl TableSpec {
    pub(crate) const fn of<T: Table>() -> Self {
        Self {
            name: T::NAME,
            columns: T::COLUMNS,
        }
    }

    fn ddl(&self) -> String {
        let columns = std::iter::once("tool TEXT NOT NULL".to_string())
            .chain(self.columns.iter().map(|column| {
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
            }))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "CREATE TABLE \"{0}\"({columns}) STRICT;\nCREATE INDEX \"{0}_tool\" ON \"{0}\"(tool);",
            self.name
        )
    }
}

/// The complete schema of this binary.
pub(crate) fn schema() -> String {
    crate::schema::TABLES
        .iter()
        .map(TableSpec::ddl)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Schema identity: any change to a declaration produces a different version,
/// so an older or newer database is recreated rather than migrated.
fn schema_version() -> i64 {
    let digest = crate::util::stable_hash(&schema());
    i64::from_str_radix(&digest[..7], 16).unwrap_or(1)
}

/// An open evidence database.
pub(crate) struct Store {
    connection: Connection,
    _database: Database,
    path: PathBuf,
}

impl Store {
    /// Opens `lens.db` in `output_dir`, creating it, or recreating it when the
    /// file is not a current-schema RQL database.
    pub(crate) fn open(output_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(output_dir)
            .with_context(|| format!("creating {}", output_dir.display()))?;
        let path = output_dir.join(FILE_NAME);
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
        let mut header = [0_u8; 16];
        let sqlite = std::fs::File::open(path)
            .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header))
            .is_ok_and(|()| &header == b"SQLite format 3\0");
        sqlite
            && Self::connect(path).is_ok_and(|store| {
                store.pragma("application_id").ok() == Some(APPLICATION_ID)
                    && store.pragma("user_version").ok() == Some(schema_version())
            })
    }

    fn connect(path: &Path) -> Result<Self> {
        let name = path.to_str().context("database path must be UTF-8")?;
        let deadline = Instant::now() + OPEN_TIMEOUT;
        loop {
            // Turso briefly holds an exclusive lock while another process opens
            // the file; retry until the deadline instead of failing at once.
            let attempt = block_on(async {
                let database = Builder::new_local(name)
                    .with_io(IoBackend::Default)
                    .experimental_multiprocess_wal(cfg!(unix))
                    .build()
                    .await?;
                let connection = database.connect()?;
                connection.busy_timeout(OPEN_TIMEOUT)?;
                anyhow::Ok((database, connection))
            });
            match attempt {
                Ok((database, connection)) => {
                    return Ok(Self {
                        connection,
                        _database: database,
                        path: path.to_path_buf(),
                    });
                }
                Err(error) if Instant::now() < deadline => {
                    let _ = error;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("opening {}", path.display()));
                }
            }
        }
    }

    fn create(&self) -> Result<()> {
        block_on(self.connection.execute_batch(format!(
            "BEGIN IMMEDIATE;\n{}\nPRAGMA application_id={APPLICATION_ID};\nPRAGMA user_version={};\nCOMMIT;",
            schema(),
            schema_version()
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
        block_on(self.connection.execute("BEGIN IMMEDIATE", ()))
            .context("starting evidence transaction")?;
        let transaction = Transaction {
            connection: &self.connection,
        };
        match write(&transaction) {
            Ok(value) => {
                block_on(self.connection.execute("COMMIT", ())).context("committing evidence")?;
                Ok(value)
            }
            Err(error) => {
                block_on(self.connection.execute("ROLLBACK", ()))
                    .context("rolling back evidence after a failed write")?;
                Err(error)
            }
        }
    }

    /// All rows of `T` written by `tool`, in insertion order.
    pub(crate) fn rows<T: Table>(&self, tool: &str) -> Result<Vec<T>> {
        select(&self.connection, Some(tool))
    }

    /// Every row of `T` with its producing tool, in insertion order.
    pub(crate) fn all_rows_with_tool<T: Table>(&self) -> Result<Vec<(String, T)>> {
        let columns = T::COLUMNS
            .iter()
            .map(|column| format!("\"{}\"", column.name))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("SELECT tool, {columns} FROM \"{}\" ORDER BY rowid", T::NAME);
        block_on(async {
            let mut rows = self.connection.query(&sql, ()).await?;
            let mut output = Vec::new();
            while let Some(row) = rows.next().await? {
                let mut values = (0..=T::COLUMNS.len())
                    .map(|index| row.get_value(index))
                    .collect::<turso::Result<Vec<_>>>()?
                    .into_iter();
                let tool = String::from_sql(values.next().unwrap_or(Value::Null))?;
                output.push((tool, T::decode(&mut values)?));
            }
            anyhow::Ok(output)
        })
        .with_context(|| format!("reading {}", T::NAME))
    }
}

/// Write access inside [`Store::transaction`].
pub(crate) struct Transaction<'a> {
    connection: &'a Connection,
}

impl Transaction<'_> {
    /// Deletes every row `tool` previously published, in every table.
    pub(crate) fn clear(&self, tool: &str) -> Result<()> {
        for table in crate::schema::TABLES {
            block_on(self.connection.execute(
                format!("DELETE FROM \"{}\" WHERE tool = ?1", table.name),
                [tool],
            ))
            .with_context(|| format!("clearing {} rows of {tool}", table.name))?;
        }
        Ok(())
    }

    /// Inserts rows attributed to `tool`.
    pub(crate) fn insert<T: Table>(&self, tool: &str, rows: &[T]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let columns = std::iter::once("tool")
            .chain(T::COLUMNS.iter().map(|column| column.name))
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = (1..=T::COLUMNS.len() + 1)
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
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
                values.extend(row.values());
                ensure!(
                    values.len() == T::COLUMNS.len() + 1,
                    "{} row arity mismatch",
                    T::NAME
                );
                statement.execute(values).await?;
            }
            anyhow::Ok(())
        })
        .with_context(|| format!("inserting {} rows for {tool}", T::NAME))
    }
}

fn select<T: Table>(connection: &Connection, tool: Option<&str>) -> Result<Vec<T>> {
    let columns = T::COLUMNS
        .iter()
        .map(|column| format!("\"{}\"", column.name))
        .collect::<Vec<_>>()
        .join(", ");
    let filter = if tool.is_some() {
        " WHERE tool = ?1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {columns} FROM \"{}\"{filter} ORDER BY rowid",
        T::NAME
    );
    block_on(async {
        let mut rows = match tool {
            Some(tool) => connection.query(&sql, [tool]).await?,
            None => connection.query(&sql, ()).await?,
        };
        let mut output = Vec::new();
        while let Some(row) = rows.next().await? {
            let values = (0..T::COLUMNS.len())
                .map(|index| row.get_value(index))
                .collect::<turso::Result<Vec<_>>>()?;
            output.push(T::decode(&mut values.into_iter())?);
        }
        anyhow::Ok(output)
    })
    .with_context(|| format!("reading {}", T::NAME))
}

fn remove_database(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-tshm", "-log"] {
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
    use super::*;

    table! {
        struct Probe in "probe_rows" {
            name: String,
            count: usize,
            score: Option<f64>,
            flag: bool,
        }
    }

    #[test]
    fn declared_columns_produce_strict_typed_ddl() {
        let ddl = TableSpec::of::<Probe>().ddl();
        assert!(ddl.contains("CREATE TABLE \"probe_rows\"(tool TEXT NOT NULL, \"name\" TEXT NOT NULL, \"count\" INTEGER NOT NULL, \"score\" REAL, \"flag\" INTEGER NOT NULL CHECK(\"flag\" IN (0, 1))) STRICT;"));
        assert!(ddl.contains("CREATE INDEX \"probe_rows_tool\""));
    }

    #[test]
    fn publishing_replaces_one_tool_and_failures_roll_back() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path())?;
        let probe = |name: &str, count| Probe {
            name: name.into(),
            count,
            score: (count % 2 == 0).then_some(count as f64 / 2.0),
            flag: count > 1,
        };
        // Probe is not registered in the production schema; create it here.
        block_on(
            store
                .connection
                .execute_batch(TableSpec::of::<Probe>().ddl()),
        )?;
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
            bail!("producer failed")
        });
        assert!(failed.is_err());
        assert_eq!(
            store.rows::<Probe>("a")?.len(),
            2,
            "rollback keeps evidence"
        );
        assert_eq!(store.rows::<Probe>("b")?.len(), 1);
        Ok(())
    }

    #[test]
    fn databases_from_other_schemas_or_formats_are_recreated() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        std::fs::write(&path, b"not a database")?;
        let store = Store::open(directory.path())?;
        assert_eq!(store.pragma("user_version")?, schema_version());
        block_on(store.connection.execute("PRAGMA user_version=1", ()))?;
        drop(store);
        let reopened = Store::open(directory.path())?;
        assert_eq!(reopened.pragma("user_version")?, schema_version());
        assert_eq!(reopened.pragma("application_id")?, APPLICATION_ID);
        Ok(())
    }
}
