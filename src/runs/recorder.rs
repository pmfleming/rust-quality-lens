//! The process-wide recorder. Commands hand it messages and never wait on
//! the database: a dedicated thread owns the connection, so a database that
//! cannot be opened (a read-only TursoBench session blocks writers) costs the
//! command at most a bounded wait at exit.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use turso::Value;

use super::project::{Identity, identify};
use super::schema::{Project, Run, SCHEMA};
use super::store::{Opened, RunStore};
use crate::config::LensConfig;

/// How long the command waits at exit for a database that has not opened.
const UNOPENED_WAIT: Duration = Duration::from_secs(3);
/// How long the command waits at exit for outstanding writes.
const WRITE_WAIT: Duration = Duration::from_secs(30);

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Succeeded,
    Failed,
    Panicked,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Panicked => "panicked",
        }
    }
}

enum Message {
    Start(Box<Run>),
    Project {
        root: PathBuf,
        name: String,
        record: bool,
    },
    Finish {
        ended_at: String,
        duration_ms: i64,
        status: Status,
        error: Option<String>,
    },
}

struct Recorder {
    run_id: String,
    path: PathBuf,
    started: Instant,
    sender: Mutex<Option<Sender<Message>>>,
    done: Mutex<Option<Receiver<std::result::Result<(), String>>>>,
    opened: Arc<AtomicBool>,
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

fn send(message: Message) {
    if let Some(recorder) = RECORDER.get()
        && let Ok(sender) = recorder.sender.lock()
        && let Some(sender) = sender.as_ref()
    {
        let _ = sender.send(message);
    }
}

/// The id of the run this process is recording, if any.
pub(crate) fn current_run_id() -> Option<&'static str> {
    RECORDER.get().map(|recorder| recorder.run_id.as_str())
}

/// Starts recording this process's run of `command`, unless run history is
/// switched off.
pub(crate) fn start(command: &str) {
    let Some(path) = super::database_path() else {
        return;
    };
    let now = crate::clock::now();
    let run_id = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:03}Z-{}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond(),
        std::process::id()
    );
    let run = Run {
        run_id: run_id.clone(),
        parent_run_id: std::env::var(super::PARENT_RUN_ENV).ok(),
        project_id: None,
        command: command.to_string(),
        arguments: arguments(),
        working_directory: std::env::current_dir()
            .map(|directory| crate::util::normalize_slashes(&directory))
            .unwrap_or_default(),
        started_at: crate::clock::rfc3339(now),
        ended_at: None,
        duration_ms: None,
        status: "running".into(),
        error: None,
        rqlens_version: env!("CARGO_PKG_VERSION").into(),
        rqlens_build: build_identity(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        host: hostname::get()
            .ok()
            .map(|host| host.to_string_lossy().into_owned()),
        pid: i64::from(std::process::id()),
        project_root: None,
        revision: None,
        dirty: None,
    };
    let (sender, messages) = channel();
    let (finished, done) = channel();
    let opened = Arc::new(AtomicBool::new(false));
    let recorder = Recorder {
        run_id,
        path: path.clone(),
        started: Instant::now(),
        sender: Mutex::new(Some(sender)),
        done: Mutex::new(Some(done)),
        opened: opened.clone(),
    };
    if RECORDER.set(recorder).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("rqlens-run-history".into())
        .spawn(move || {
            let result = work(&path, messages, &opened).map_err(|error| format!("{error:#}"));
            let _ = finished.send(result);
        });
    if spawned.is_ok() {
        send(Message::Start(Box::new(run)));
    }
}

/// Tells the recorder which project a loaded configuration measures.
pub(crate) fn project_loaded(config: &LensConfig) {
    send(Message::Project {
        root: config.project_root.clone(),
        name: config.project_name.clone(),
        record: config.runs.record,
    });
}

/// Records how the run ended and waits, boundedly, for the record to be
/// written. Problems are reported on stderr and never fail the command.
pub(crate) fn finish(status: Status, error: Option<String>) {
    let Some(recorder) = RECORDER.get() else {
        return;
    };
    let duration_ms = i64::try_from(recorder.started.elapsed().as_millis()).unwrap_or(i64::MAX);
    send(Message::Finish {
        ended_at: crate::clock::now_rfc3339(),
        duration_ms,
        status,
        error,
    });
    // Closing the channel lets the recorder finish once it has drained it.
    if let Ok(mut sender) = recorder.sender.lock() {
        sender.take();
    }
    let Some(done) = recorder.done.lock().ok().and_then(|mut done| done.take()) else {
        return;
    };
    let path = recorder.path.display();
    let opened = recorder.opened.load(Ordering::SeqCst);
    let wait = if opened { WRITE_WAIT } else { UNOPENED_WAIT };
    match done.recv_timeout(wait) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("rqlens: run history incomplete in {path}: {error}"),
        Err(_) if !recorder.opened.load(Ordering::SeqCst) => eprintln!(
            "rqlens: run not recorded: {path} did not open within {}s. A read-only TursoBench \
             session blocks writers; open the database read-write to keep recording.",
            wait.as_secs()
        ),
        Err(_) => eprintln!(
            "rqlens: run history still writing to {path} after {}s; the run stays unfinished",
            wait.as_secs()
        ),
    }
}

/// The command line after the program name, quoting arguments that contain
/// whitespace.
fn arguments() -> String {
    std::env::args()
        .skip(1)
        .map(|argument| {
            if argument.is_empty() || argument.chars().any(char::is_whitespace) {
                format!("'{argument}'")
            } else {
                argument
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Distinguishes builds of one version by the executable's size and
/// modification time.
fn build_identity() -> String {
    std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|metadata| {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|age| age.as_nanos())
                .unwrap_or_default();
            crate::util::stable_hash(&format!("{}\0{modified}", metadata.len()))
        })
        .unwrap_or_else(|_| "unknown".into())
}

fn work(path: &std::path::Path, messages: Receiver<Message>, opened: &AtomicBool) -> Result<()> {
    let opened_store = RunStore::open(path, &SCHEMA)?;
    opened_store.report_moved(path);
    let Opened { store, .. } = opened_store;
    opened.store(true, Ordering::SeqCst);
    let mut state = State {
        store,
        run: None,
        forgotten: false,
        identities: BTreeMap::new(),
    };
    let mut first_error = None;
    for message in messages {
        if let Err(error) = state.handle(message) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// The recorder thread's view of the run.
struct State {
    store: RunStore,
    run: Option<Run>,
    /// The run's project opted out with `[runs] record = false`.
    forgotten: bool,
    identities: BTreeMap<PathBuf, Identity>,
}

impl State {
    fn handle(&mut self, message: Message) -> Result<()> {
        if self.forgotten {
            return Ok(());
        }
        match message {
            Message::Start(run) => {
                self.store.upsert(std::slice::from_ref(&*run), &[])?;
                self.run = Some(*run);
            }
            Message::Project { root, name, record } => self.project(root, name, record)?,
            Message::Finish {
                ended_at,
                duration_ms,
                status,
                error,
            } => {
                if let Some(run) = self.run.as_mut() {
                    run.ended_at = Some(ended_at);
                    run.duration_ms = Some(duration_ms);
                    run.status = status.name().into();
                    run.error = error;
                    self.store.upsert(std::slice::from_ref(run), &[])?;
                }
            }
        }
        Ok(())
    }

    fn project(&mut self, root: PathBuf, name: String, record: bool) -> Result<()> {
        let first = self
            .run
            .as_ref()
            .is_some_and(|run| run.project_id.is_none());
        if !record {
            if first {
                // The run's own project opted out: keep nothing of this run.
                self.forget()?;
            }
            return Ok(());
        }
        let identity = self
            .identities
            .entry(root.clone())
            .or_insert_with(|| identify(&root))
            .clone();
        let now = crate::clock::now_rfc3339();
        self.store.upsert(
            &[Project {
                project_id: identity.project_id.clone(),
                name,
                root_commit: identity.root_commit,
                relative_root: identity.relative_root,
                path: crate::util::normalize_slashes(&root),
                first_seen: now.clone(),
                last_seen: now,
            }],
            &["first_seen"],
        )?;
        if first && let Some(run) = self.run.as_mut() {
            run.project_id = Some(identity.project_id);
            run.project_root = Some(crate::util::normalize_slashes(&root));
            run.revision = identity.revision;
            run.dirty = identity.dirty;
            self.store.upsert(std::slice::from_ref(run), &[])?;
        }
        Ok(())
    }

    fn forget(&mut self) -> Result<()> {
        self.forgotten = true;
        if let Some(run) = self.run.take() {
            self.store.execute(
                "DELETE FROM run WHERE run_id = ?1",
                vec![Value::Text(run.run_id)],
            )?;
        }
        Ok(())
    }
}
