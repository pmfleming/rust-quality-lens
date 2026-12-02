//! The recorder thread: turns the messages a command sends into run-history
//! rows. It owns the database connection, so commands never wait on it.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use anyhow::Result;
use turso::Value;

use super::capture::{ProjectRef, Staged, deterministic};
use super::lifecycle::{Scope, Seen, Sighting, follow};
use super::project::{Identity, identify};
use super::schema::{
    Outcome, OutcomeFile, Project, Run, RunCapability, RunCommand, RunGap, RunMetric, RunModule,
    RunPhase, RunPolicy, RunTool, SCHEMA,
};
use super::store::RunStore;
use crate::schema::{AdoptionCapability, ModuleHotspot, RepositoryOutcome};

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

pub(super) enum Message {
    Start(Box<Run>),
    Project(ProjectRef),
    Staged(Box<Staged>),
    /// `measure` started producing a tool.
    ToolStarted(String),
    /// How long `measure` spent producing and publishing a tool.
    Timed {
        tool: String,
        duration_ms: i64,
    },
    /// An evidence transaction ended; `published` when it committed.
    Settled {
        transaction: u64,
        published: bool,
    },
    /// A `check` outcome, keyed when written.
    Policy(ProjectRef, Box<RunPolicy>),
    Step(Step),
    /// Something could not be captured; reported when the run ends.
    Problem(String),
    Finish {
        ended_at: String,
        duration_ms: i64,
        status: Status,
        error: Option<String>,
    },
}

/// A finished phase or child process, numbered and keyed when written.
pub(super) enum Step {
    Phase(RunPhase),
    Command(RunCommand),
}

impl Step {
    fn write(
        self,
        store: &RunStore,
        run_id: String,
        ordinal: i64,
        tool: Option<String>,
    ) -> Result<()> {
        match self {
            Self::Phase(phase) => store.upsert(
                &[RunPhase {
                    run_id,
                    ordinal,
                    tool,
                    ..phase
                }],
                &[],
            ),
            Self::Command(command) => store.upsert(
                &[RunCommand {
                    run_id,
                    ordinal,
                    tool,
                    ..command
                }],
                &[],
            ),
        }
    }
}

/// Opens the database, then writes every message until the channel closes.
pub(super) fn work(path: &Path, messages: Receiver<Message>, opened: &AtomicBool) -> Result<()> {
    let opened_store = RunStore::open(path, &SCHEMA)?;
    opened_store.report_moved(path);
    opened.store(true, Ordering::SeqCst);
    let mut state = State::new(opened_store.store);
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
    /// Publications whose evidence transaction has not ended yet.
    pending: Vec<Staged>,
    /// Publications written so far in this run.
    ordinal: i64,
    /// Phases and commands written so far in this run.
    steps: i64,
    /// The tool `measure` is producing.
    current_tool: Option<String>,
}

impl State {
    fn new(store: RunStore) -> Self {
        Self {
            store,
            run: None,
            forgotten: false,
            identities: BTreeMap::new(),
            pending: Vec::new(),
            ordinal: 0,
            steps: 0,
            current_tool: None,
        }
    }

    fn handle(&mut self, message: Message) -> Result<()> {
        if self.forgotten {
            return Ok(());
        }
        match message {
            Message::Start(run) => {
                let own = run.run_id.clone();
                self.run = Some(*run);
                self.save_run()?;
                super::abandoned::mark(&self.store, Some(&own))
            }
            Message::Project(project) => self.project(&project),
            Message::Staged(staged) => {
                if staged.project.record {
                    self.pending.push(*staged);
                }
                Ok(())
            }
            Message::ToolStarted(tool) => {
                self.current_tool = Some(tool);
                Ok(())
            }
            Message::Timed { tool, duration_ms } => {
                self.timed(&tool, duration_ms);
                Ok(())
            }
            Message::Settled {
                transaction,
                published,
            } => self.settle(Some(transaction), published),
            Message::Policy(project, policy) => self.policy(&project, *policy),
            Message::Step(step) => self.step(step),
            Message::Problem(problem) => Err(anyhow::anyhow!(problem)),
            Message::Finish {
                ended_at,
                duration_ms,
                status,
                error,
            } => self.finish(ended_at, duration_ms, status, error),
        }
    }

    fn save_run(&self) -> Result<()> {
        match &self.run {
            Some(run) => self.store.upsert(std::slice::from_ref(run), &[]),
            None => Ok(()),
        }
    }

    fn run_id(&self) -> Option<String> {
        self.run.as_ref().map(|run| run.run_id.clone())
    }

    fn timed(&mut self, tool: &str, duration_ms: i64) {
        self.current_tool = None;
        if let Some(staged) = self
            .pending
            .iter_mut()
            .rev()
            .find(|staged| staged.tool == tool && staged.duration_ms.is_none())
        {
            staged.duration_ms = Some(duration_ms);
        }
    }

    /// Writes one phase or command, numbered in the order they ended.
    fn step(&mut self, step: Step) -> Result<()> {
        let Some(run_id) = self.run_id() else {
            return Ok(());
        };
        self.steps += 1;
        step.write(&self.store, run_id, self.steps, self.current_tool.clone())
    }

    fn finish(
        &mut self,
        ended_at: String,
        duration_ms: i64,
        status: Status,
        error: Option<String>,
    ) -> Result<()> {
        // A transaction that never ended published nothing.
        self.settle(None, false)?;
        // A query that worked only read evidence; keep the ones that failed,
        // which show where the schema surprised someone.
        if status == Status::Succeeded
            && self.run.as_ref().is_some_and(|run| run.command == "query")
        {
            return self.forget();
        }
        if let Some(run) = self.run.as_mut() {
            run.ended_at = Some(ended_at);
            run.duration_ms = Some(duration_ms);
            run.status = status.name().into();
            run.error = error;
        }
        self.save_run()
    }

    /// Upserts the project's row and returns its identity.
    fn ensure_project(&mut self, project: &ProjectRef) -> Result<Identity> {
        let identity = self
            .identities
            .entry(project.root.clone())
            .or_insert_with(|| identify(&project.root))
            .clone();
        let now = crate::clock::now_rfc3339();
        self.store.upsert(
            &[Project {
                project_id: identity.project_id.clone(),
                name: project.name.clone(),
                root_commit: identity.root_commit.clone(),
                relative_root: identity.relative_root.clone(),
                path: crate::util::normalize_slashes(&project.root),
                first_seen: now.clone(),
                last_seen: now,
            }],
            &["first_seen"],
        )?;
        Ok(identity)
    }

    fn project(&mut self, project: &ProjectRef) -> Result<()> {
        let first = self
            .run
            .as_ref()
            .is_some_and(|run| run.project_id.is_none());
        if !project.record {
            // The run's own project opted out: keep nothing of this run.
            return if first { self.forget() } else { Ok(()) };
        }
        let identity = self.ensure_project(project)?;
        if first && let Some(run) = self.run.as_mut() {
            run.project_id = Some(identity.project_id);
            run.project_root = Some(crate::util::normalize_slashes(&project.root));
            run.revision = identity.revision;
            run.dirty = identity.dirty;
        }
        self.save_run()
    }

    /// Writes the publications of an ended evidence transaction, or of every
    /// pending one when `transaction` is `None`.
    fn settle(&mut self, transaction: Option<u64>, published: bool) -> Result<()> {
        let (ended, pending): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|staged| transaction.is_none_or(|id| staged.transaction == id));
        self.pending = pending;
        for staged in ended {
            self.publication(staged, published)?;
        }
        Ok(())
    }

    fn publication(&mut self, mut staged: Staged, published: bool) -> Result<()> {
        let Some(run) = &self.run else {
            return Ok(());
        };
        let (run_id, build) = (run.run_id.clone(), run.rqlens_build.clone());
        let identity = self.ensure_project(&staged.project)?;
        self.ordinal += 1;
        let keys = Keys {
            run_id,
            project_id: identity.project_id.clone(),
            ordinal: self.ordinal,
        };
        let tool = keys.tool(&staged, published);
        let scope = Scope::of(staged.complete, &staged.gaps);
        let gaps = std::mem::take(&mut staged.gaps)
            .into_iter()
            .zip(0..)
            .map(|(gap, number)| keys.gap(number, gap))
            .collect::<Vec<_>>();
        let at = crate::clock::now_rfc3339();
        let root = staged.project.root.clone();
        let sighting = Sighting {
            project_id: &keys.project_id,
            root: &root,
            tool: &tool.tool,
            run_id: &keys.run_id,
            at: &at,
            build: &build,
            config_digest: tool.config_digest.as_deref(),
            scope,
        };
        let state = ProjectState::of(&keys, &identity, staged);
        self.store.transaction(|store| {
            store.upsert(std::slice::from_ref(&tool), &[])?;
            store.upsert(&gaps, &[])?;
            if published {
                state.write(store, &sighting)?;
            }
            Ok(())
        })
    }

    fn policy(&mut self, project: &ProjectRef, policy: RunPolicy) -> Result<()> {
        let Some(run_id) = self.run_id().filter(|_| project.record) else {
            return Ok(());
        };
        let project_id = self.ensure_project(project)?.project_id;
        self.store.upsert(
            &[RunPolicy {
                run_id,
                project_id,
                ..policy
            }],
            &[],
        )
    }

    fn forget(&mut self) -> Result<()> {
        self.forgotten = true;
        self.pending.clear();
        let Some(run) = self.run.take() else {
            return Ok(());
        };
        // Children first, so foreign keys hold; loading the configuration
        // already ran commands before the project said to record nothing.
        self.store.transaction(|store| {
            for table in RUN_CHILDREN.iter().chain(&["run"]) {
                store.execute(
                    &format!("DELETE FROM \"{table}\" WHERE run_id = ?1"),
                    vec![Value::Text(run.run_id.clone())],
                )?;
            }
            Ok(())
        })
    }
}

/// Tables holding one run's own rows, children before parents.
const RUN_CHILDREN: [&str; 8] = [
    "run_gap",
    "run_metric",
    "run_tool",
    "run_module",
    "run_policy",
    "run_capability",
    "run_phase",
    "run_command",
];

/// What identifies one publication's rows.
struct Keys {
    run_id: String,
    project_id: String,
    ordinal: i64,
}

impl Keys {
    fn tool(&self, staged: &Staged, published: bool) -> RunTool {
        RunTool {
            run_id: self.run_id.clone(),
            ordinal: self.ordinal,
            tool: staged.tool.clone(),
            project_id: Some(self.project_id.clone()),
            store: staged.store.clone(),
            published,
            complete: staged.complete,
            deterministic: deterministic(&staged.tool),
            duration_ms: staged.duration_ms,
            row_count: staged.row_count,
            rows_digest: staged.rows_digest.clone(),
            input_digest: staged.input_digest.clone(),
            config_digest: staged.config_digest.clone(),
            rustc_version: staged.rustc_version.clone(),
            source_digest: staged.source_digest.clone(),
        }
    }

    fn gap(&self, gap: i64, (kind, detail): (String, String)) -> RunGap {
        RunGap {
            run_id: self.run_id.clone(),
            ordinal: self.ordinal,
            gap,
            kind,
            detail,
        }
    }

    fn metric(&self, (name, value): (String, f64)) -> RunMetric {
        RunMetric {
            run_id: self.run_id.clone(),
            ordinal: self.ordinal,
            name,
            value,
        }
    }

    fn module(&self, path: String) -> RunModule {
        RunModule {
            run_id: self.run_id.clone(),
            project_id: self.project_id.clone(),
            path,
            ..RunModule::default()
        }
    }

    fn hotspot(&self, module: ModuleHotspot) -> RunModule {
        let count = |count: Option<usize>| count.and_then(|count| i64::try_from(count).ok());
        RunModule {
            module_key: Some(module.module_key),
            sloc: count(Some(module.sloc)),
            functions: count(module.function_count),
            cyclomatic_max: count(module.cyclomatic_max),
            cognitive_max: count(module.cognitive_max),
            score: module.score,
            risk_level: Some(module.risk_level),
            ..self.module(module.path)
        }
    }

    fn coverage(&self, (path, percent): (String, f64)) -> RunModule {
        RunModule {
            line_coverage_percent: Some(percent),
            ..self.module(path)
        }
    }

    fn capability(&self, capability: AdoptionCapability) -> RunCapability {
        RunCapability {
            run_id: self.run_id.clone(),
            project_id: self.project_id.clone(),
            capability: capability.capability,
            tier: capability.tier,
            applicable: capability.applicable,
            status: capability.status,
            gate: capability.gate,
            changed_percent: capability.changed_percent,
            detail: capability.detail,
        }
    }
}

/// What a committed publication says about the project.
struct ProjectState {
    metrics: Vec<RunMetric>,
    modules: Vec<RunModule>,
    coverage: Vec<RunModule>,
    capabilities: Vec<RunCapability>,
    outcomes: Vec<Outcome>,
    outcome_files: Vec<OutcomeFile>,
    findings: Vec<Seen>,
}

impl ProjectState {
    fn of(keys: &Keys, identity: &Identity, staged: Staged) -> Self {
        let (outcomes, outcome_files) = outcome_rows(identity, &keys.run_id, staged.outcomes);
        Self {
            metrics: staged
                .metrics
                .into_iter()
                .map(|row| keys.metric(row))
                .collect(),
            modules: staged
                .modules
                .into_iter()
                .map(|row| keys.hotspot(row))
                .collect(),
            coverage: staged
                .coverage
                .into_iter()
                .map(|row| keys.coverage(row))
                .collect(),
            capabilities: staged
                .capabilities
                .into_iter()
                .map(|row| keys.capability(row))
                .collect(),
            outcomes,
            outcome_files,
            findings: staged.findings,
        }
    }

    fn write(self, store: &RunStore, sighting: &Sighting<'_>) -> Result<()> {
        store.upsert(&self.metrics, &[])?;
        store.upsert(&self.modules, &["line_coverage_percent"])?;
        store.upsert(&self.coverage, HOTSPOT_COLUMNS)?;
        store.upsert(&self.capabilities, &[])?;
        store.upsert(&self.outcomes, &["first_run_id"])?;
        store.upsert(&self.outcome_files, &[])?;
        follow(store, sighting, self.findings)
    }
}

/// `run_module` columns that only hotspots fill, kept when coverage merges in.
const HOTSPOT_COLUMNS: &[&str] = &[
    "module_key",
    "sloc",
    "functions",
    "cyclomatic_max",
    "cognitive_max",
    "score",
    "risk_level",
];

/// Outcome commits and the Rust files each touched. Outcome paths come from
/// `git log`, relative to the repository; findings are relative to the
/// project, which may be a subdirectory.
fn outcome_rows(
    identity: &Identity,
    run_id: &str,
    outcomes: Vec<RepositoryOutcome>,
) -> (Vec<Outcome>, Vec<OutcomeFile>) {
    let project_id = identity.project_id.as_str();
    let prefix = identity
        .relative_root
        .as_deref()
        .filter(|root| *root != ".")
        .map(|root| format!("{root}/"))
        .unwrap_or_default();
    let mut files = Vec::new();
    let outcomes = outcomes
        .into_iter()
        .map(|outcome| {
            files.extend(
                outcome
                    .paths
                    .lines()
                    .filter(|path| path.ends_with(".rs"))
                    .filter_map(|path| path.strip_prefix(prefix.as_str()))
                    .map(|path| OutcomeFile {
                        project_id: project_id.into(),
                        commit_hash: outcome.commit.clone(),
                        kind: outcome.kind.clone(),
                        path: path.into(),
                    }),
            );
            Outcome {
                project_id: project_id.into(),
                commit_hash: outcome.commit,
                kind: outcome.kind,
                timestamp: outcome.timestamp,
                subject: outcome.subject,
                evidence_class: outcome.evidence_class,
                first_run_id: run_id.into(),
            }
        })
        .collect();
    (outcomes, files)
}

#[cfg(test)]
mod tests {
    use super::{Message, ProjectRef, Run, RunStore, SCHEMA, Staged, State, Status};
    use anyhow::Result;
    use std::path::Path;

    fn staged(transaction: u64, tool: &str, root: &Path) -> Box<Staged> {
        Box::new(Staged {
            transaction,
            tool: tool.into(),
            project: ProjectRef {
                root: root.to_path_buf(),
                name: "fixture".into(),
                record: true,
            },
            store: "target/analysis".into(),
            complete: Some(false),
            input_digest: Some("input".into()),
            config_digest: Some("config".into()),
            rustc_version: None,
            source_digest: None,
            row_count: 3,
            rows_digest: "digest".into(),
            gaps: vec![("missing".into(), "coverage".into())],
            metrics: vec![("sloc".into(), 29.0)],
            modules: Vec::new(),
            coverage: vec![("src/lib.rs".into(), 80.0)],
            findings: Vec::new(),
            capabilities: Vec::new(),
            outcomes: Vec::new(),
            duration_ms: None,
        })
    }

    #[test]
    fn only_committed_publications_record_project_state() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("project");
        std::fs::create_dir(&root)?;
        let mut state =
            State::new(RunStore::open(&directory.path().join("runs.db"), &SCHEMA)?.store);
        let settled = |transaction, published| Message::Settled {
            transaction,
            published,
        };
        state.handle(Message::Start(Box::new(Run {
            run_id: "r1".into(),
            command: "measure".into(),
            status: "running".into(),
            ..Run::default()
        })))?;
        state.handle(Message::Staged(staged(1, "hotspots", &root)))?;
        state.handle(Message::Timed {
            tool: "hotspots".into(),
            duration_ms: 5,
        })?;
        state.handle(Message::Staged(staged(2, "clones", &root)))?;
        state.handle(Message::Staged(staged(3, "map", &root)))?;
        state.handle(settled(1, true))?;
        state.handle(settled(2, false))?;
        // Transaction 3 never ends before the run does.
        state.handle(Message::Finish {
            ended_at: "2026-11-26T00:00:01Z".into(),
            duration_ms: 1000,
            status: Status::Succeeded,
            error: None,
        })?;
        let tools = state.store.query_json(
            "SELECT tool, published, duration_ms, \
             (SELECT COUNT(*) FROM run_gap g WHERE g.run_id = t.run_id AND g.ordinal = t.ordinal) AS gaps, \
             (SELECT COUNT(*) FROM run_metric m WHERE m.run_id = t.run_id AND m.ordinal = t.ordinal) AS metrics \
             FROM run_tool t ORDER BY ordinal",
        )?;
        let summary = tools
            .iter()
            .map(|row| {
                (
                    row["tool"].as_str().unwrap_or_default().to_string(),
                    row["published"].as_i64(),
                    row["duration_ms"].as_i64(),
                    row["gaps"].as_i64(),
                    row["metrics"].as_i64(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                ("hotspots".to_string(), Some(1), Some(5), Some(1), Some(1)),
                ("clones".to_string(), Some(0), None, Some(1), Some(0)),
                ("map".to_string(), Some(0), None, Some(1), Some(0)),
            ]
        );
        let modules = state
            .store
            .query_json("SELECT path, line_coverage_percent FROM run_module")?;
        assert_eq!(modules.len(), 1, "discarded state is not kept");
        assert_eq!(modules[0]["line_coverage_percent"], 80.0);
        Ok(())
    }
}
