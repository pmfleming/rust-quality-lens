//! Keeping a Turso database's write-ahead log bounded.
//!
//! Turso (0.8.3) folds its log back into the database only in part on its
//! own. After a commit that leaves more than 1,000 frames in the log it
//! copies them into the database (a passive checkpoint), and a later write of
//! the same process may then start the log over. It truncates the log only
//! when a connection is closed, which the `turso` crate's `Connection` never
//! does, and a process that opens the database does not start the log over
//! before its first commit, which appends. A command that commits once, such
//! as `measure hotspots`, left the log longer by about all the evidence it
//! wrote. Turso's shared frame index (the `-tshm` file) holds at most
//! [`INDEXED_FRAMES`]; once it is full, a transaction that has to add frames
//! (spilling its dirty pages, or committing) is told the database is locked
//! until the busy timeout, which for `lens.db` is an hour of retrying at full
//! CPU.
//!
//! So the stores truncate the log themselves: `lens.db` after every commit
//! and on open, run history on open when its log is unexpectedly long.
use super::Store;
use anyhow::{Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};
use turso::{Connection, Value};

/// Frames Turso's shared frame index holds: 64 blocks of 4,096. A
/// transaction that has to add frames to a log this long is told the
/// database is locked.
pub(crate) const INDEXED_FRAMES: u64 = 64 * 4096;
/// A log still larger than this after an attempt to truncate it is
/// reported: a quarter of what the frame index holds with 4 KiB pages.
pub(crate) const LARGE_LOG_BYTES: u64 = 256 << 20;
const LOG_HEADER_BYTES: u64 = 32;
const FRAME_HEADER_BYTES: u64 = 24;

/// The log beside `database`.
pub(crate) fn log_path(database: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", database.display()))
}

/// Bytes in the log beside `database`; 0 when there is none.
pub(crate) fn log_bytes(database: &Path) -> u64 {
    std::fs::metadata(log_path(database)).map_or(0, |metadata| metadata.len())
}

/// Frames in the log beside `database`, from its length and the page size
/// its header records; 0 when it has no valid header.
fn log_frames(database: &Path) -> u64 {
    let mut header = [0_u8; LOG_HEADER_BYTES as usize];
    let read = std::fs::File::open(log_path(database))
        .and_then(|mut file| file.read_exact(&mut header).and_then(|()| file.metadata()));
    let Ok(metadata) = read else {
        return 0;
    };
    let page_size = u64::from(u32::from_be_bytes([
        header[8], header[9], header[10], header[11],
    ]));
    if page_size == 0 {
        return 0;
    }
    metadata.len().saturating_sub(LOG_HEADER_BYTES) / (page_size + FRAME_HEADER_BYTES)
}

/// Copies every frame of the log into the database and truncates the log to
/// zero bytes. Returns `false` without waiting when another connection
/// still reads from the log or writes, which keeps the log for now.
pub(crate) fn truncate(connection: &Connection) -> Result<bool> {
    let (_, rows) = crate::store::query_values(connection, "PRAGMA wal_checkpoint(TRUNCATE)", ())?;
    // The first column is 1 when the checkpoint was busy.
    Ok(matches!(
        rows.first().and_then(|row| row.first()),
        Some(Value::Integer(0))
    ))
}

/// On open: truncates a log longer than `bound` bytes. A log that is then
/// still past [`INDEXED_FRAMES`] is an error that says how to `reset` the
/// store, instead of a hang; one still past [`LARGE_LOG_BYTES`] is a
/// warning. Returns the bytes truncated, if any.
pub(crate) fn bound_on_open(
    database: &Path,
    connection: &Connection,
    bound: u64,
    reset: &str,
) -> Result<Option<u64>> {
    let before = log_bytes(database);
    if before <= bound {
        return Ok(None);
    }
    if truncate(connection).unwrap_or(false) {
        return Ok(Some(before));
    }
    let frames = log_frames(database);
    if frames > INDEXED_FRAMES {
        bail!(
            "the write-ahead log {} holds {frames} frames ({}), more than the {INDEXED_FRAMES} \
             Turso can index, and could not be folded into the database because another \
             process is using it; stop the other rqlens processes and run again, or {reset}",
            log_path(database).display(),
            mebibytes(log_bytes(database))
        );
    }
    warn_if_large(database, reset);
    Ok(None)
}

/// Prints a warning when the log beside `database` is past
/// [`LARGE_LOG_BYTES`].
pub(crate) fn warn_if_large(database: &Path, reset: &str) {
    let bytes = log_bytes(database);
    if bytes > LARGE_LOG_BYTES {
        eprintln!(
            "rqlens: warning: the write-ahead log {} is {} beside a {} database and could not \
             be truncated while another process uses it; it is truncated on the next run that \
             finds it unused, or {reset}",
            log_path(database).display(),
            mebibytes(bytes),
            mebibytes(std::fs::metadata(database).map_or(0, |metadata| metadata.len()))
        );
    }
}

/// `bytes` in MiB with one decimal.
pub(crate) fn mebibytes(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / f64::from(1 << 20))
}

impl Store {
    /// What to do with a store whose log cannot be truncated.
    fn reset_hint(&self) -> String {
        format!(
            "delete {0} with its {0}-wal and {0}-tshm files: it holds only current evidence, which \
             the next `rqlens measure` produces again",
            self.path.display()
        )
    }

    /// Truncates a log an earlier process left, or says why
    /// it cannot.
    pub(super) fn bound_log_on_open(&self) -> Result<()> {
        if log_bytes(&self.path) == 0 {
            return Ok(());
        }
        let mut phase = crate::runs::phase("evidence-checkpoint");
        let truncated = bound_on_open(&self.path, &self.connection, 0, &self.reset_hint())?;
        phase.detail(truncated.map_or("on open: busy".into(), |bytes| {
            format!("on open: {}", mebibytes(bytes))
        }));
        Ok(())
    }

    /// Truncates the log a commit wrote, unless another connection still
    /// reads from it; a failure leaves the committed evidence as it is.
    pub(super) fn truncate_log(&self) {
        if log_bytes(&self.path) == 0 {
            return;
        }
        let mut phase = crate::runs::phase("evidence-checkpoint");
        if !truncate(&self.connection).unwrap_or(false) {
            phase.detail("busy");
            warn_if_large(&self.path, &self.reset_hint());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{INDEXED_FRAMES, bound_on_open, log_bytes, log_path, mebibytes, truncate};
    use crate::store::{FILE_NAME, Store, Table, TableSpec, connect};
    use anyhow::Result;
    use futures_lite::future::block_on;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use turso::{Connection, Database};

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Row {
        name: String,
        text: String,
    }

    impl Table for Row {
        const NAME: &'static str = "log_rows";
    }

    const ROWS: usize = 4000;

    fn rows(round: usize) -> Vec<Row> {
        (0..ROWS)
            .map(|index| Row {
                name: format!("row {round} {index}"),
                text: "evidence ".repeat(30),
            })
            .collect()
    }

    fn create_table(directory: &Path) -> Result<()> {
        let store = Store::open(directory)?;
        block_on(
            store
                .connection
                .execute_batch(TableSpec::of::<Row>().ddl()?),
        )?;
        Ok(())
    }

    #[test]
    fn repeated_publications_leave_no_log_behind() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join(FILE_NAME);
        create_table(directory.path())?;
        for round in 0..4 {
            // A new store each round, as each rqlens process opens one.
            let store = Store::open(directory.path())?;
            store.transaction(|tx| {
                tx.clear("probe")?;
                tx.insert("probe", &rows(round))
            })?;
            assert_eq!(log_bytes(&database), 0, "after publication {round}");
        }
        let store = Store::open(directory.path())?;
        assert!(
            store.rows::<Row>("probe")? == rows(3),
            "the last publication"
        );
        Ok(())
    }

    /// Publishes like the builds before the fix: commit, never truncate,
    /// a new process (database) each round.
    fn publish_without_truncating(database: &Path, round: usize) -> Result<()> {
        let (_database, connection) = connect(database, Duration::from_secs(10), Duration::ZERO)?;
        block_on(async {
            connection.execute("BEGIN IMMEDIATE", ()).await?;
            connection.execute("DELETE FROM log_rows", ()).await?;
            let mut insert = connection
                .prepare("INSERT INTO log_rows(tool, name, text) VALUES('probe', ?1, ?2)")
                .await?;
            for row in rows(round) {
                insert.execute((row.name, row.text)).await?;
            }
            connection.execute("COMMIT", ()).await?;
            anyhow::Ok(())
        })
    }

    #[test]
    fn a_long_log_left_by_an_older_build_is_truncated_on_open() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join(FILE_NAME);
        create_table(directory.path())?;
        let mut sizes = Vec::new();
        for round in 0..6 {
            publish_without_truncating(&database, round)?;
            sizes.push(log_bytes(&database));
        }
        assert!(
            sizes.windows(2).all(|pair| pair[1] > pair[0]),
            "each process's single commit appends to the log: {sizes:?}"
        );
        let started = Instant::now();
        let store = Store::open(directory.path())?;
        assert_eq!(log_bytes(&database), 0, "opening truncates {sizes:?}");
        assert!(store.rows::<Row>("probe")? == rows(5), "nothing was lost");
        store.transaction(|tx| {
            block_on(tx.connection.execute("DELETE FROM log_rows", ()))?;
            tx.insert("probe", &rows(6))
        })?;
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(
            store.rows::<Row>("probe")? == rows(6),
            "published after opening"
        );
        Ok(())
    }

    /// A store with the test table, and a second connection reading an
    /// older snapshot of it.
    fn store_with_reader() -> Result<(tempfile::TempDir, PathBuf, Store, Database, Connection)> {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join(FILE_NAME);
        create_table(directory.path())?;
        let store = Store::open(directory.path())?;
        let (reader_database, reader) =
            connect(&database, Duration::from_secs(10), Duration::ZERO)?;
        block_on(reader.execute("BEGIN", ()))?;
        crate::store::query_values(&reader, "SELECT count(*) FROM log_rows", ())?;
        Ok((directory, database, store, reader_database, reader))
    }

    #[test]
    fn a_reader_keeps_the_log_without_blocking_the_writer() -> Result<()> {
        let (_directory, database, store, _reader_database, reader) = store_with_reader()?;
        store.transaction(|tx| tx.insert("probe", &rows(0)))?;
        assert!(log_bytes(&database) > 0, "the reader's snapshot is kept");
        assert!(!truncate(&store.connection)?, "busy, without waiting");
        assert_eq!(
            bound_on_open(&database, &store.connection, 0, "reset")?,
            None
        );
        block_on(reader.execute("COMMIT", ()))?;
        store.transaction(|tx| tx.insert("probe", &rows(1)))?;
        assert_eq!(log_bytes(&database), 0, "truncated once the reader ended");
        Ok(())
    }

    #[test]
    fn a_log_past_the_frame_index_is_an_error_naming_the_reset() -> Result<()> {
        let (_directory, database, store, _reader_database, _reader) = store_with_reader()?;
        store.transaction(|tx| tx.insert("probe", &rows(0)))?;
        // Lengthen the log past the frame index without writing it: Turso
        // only reads frames its index lists.
        let frame = 4096 + 24;
        std::fs::OpenOptions::new()
            .write(true)
            .open(log_path(&database))?
            .set_len(32 + (INDEXED_FRAMES + 1) * frame)?;
        let opened = bound_on_open(&database, &store.connection, 0, "remove the store");
        let text = opened
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default();
        assert!(text.contains("more than the 262144"), "{text}");
        assert!(text.ends_with("or remove the store"), "{text}");
        assert_eq!(mebibytes(3 << 19), "1.5 MiB");
        Ok(())
    }
}
