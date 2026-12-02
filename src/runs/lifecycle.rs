//! Following a project's findings across runs: when each was first reported,
//! when it stopped being reported and what had changed by then.
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use turso::Value;

use super::schema::{Finding, FindingEvent, event_kind, finding_status, resolution};
use super::store::RunStore;

/// A finding as one publication reported it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Seen {
    pub(super) finding_id: String,
    pub(super) identity_version: String,
    pub(super) rule_id: String,
    pub(super) severity: String,
    pub(super) path: Option<String>,
    pub(super) line: Option<i64>,
    pub(super) module_key: Option<String>,
    pub(super) message: String,
    pub(super) scope: Option<String>,
    pub(super) policy_selected: bool,
}

/// The publication that reported a set of findings.
pub(super) struct Sighting<'a> {
    pub(super) project_id: &'a str,
    pub(super) root: &'a Path,
    pub(super) tool: &'a str,
    pub(super) run_id: &'a str,
    pub(super) at: &'a str,
    pub(super) build: &'a str,
    pub(super) config_digest: Option<&'a str>,
    /// Where the publication can show that a finding is gone.
    pub(super) scope: Scope,
}

/// The files a publication measured fully, so a finding it no longer
/// reports there is gone. A gap is taken to affect only the file it names.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Scope {
    /// Every file: the publication is complete.
    Everywhere,
    /// Every file except these, which its gaps name.
    Except(BTreeSet<String>),
    /// No file: a gap names no file, or completeness is unknown.
    Nowhere,
}

impl Scope {
    /// The scope of a publication with this completeness and these
    /// `(kind, detail)` gaps, their paths relative to the project.
    pub(super) fn of(complete: Option<bool>, gaps: &[(String, String)]) -> Self {
        if complete == Some(true) {
            return Self::Everywhere;
        }
        if complete.is_none() || gaps.is_empty() {
            return Self::Nowhere;
        }
        gaps.iter()
            .map(|(_, detail)| gap_file(detail).map(str::to_string))
            .collect::<Option<BTreeSet<_>>>()
            .map_or(Self::Nowhere, Self::Except)
    }

    fn shows_gone(&self, finding: &Finding) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Except(partial) => finding
                .path
                .as_ref()
                .is_some_and(|path| !partial.contains(path)),
            Self::Nowhere => false,
        }
    }
}

/// The Rust file a gap names: per-file gaps read `path: reason` or
/// `path:line: reason`.
fn gap_file(detail: &str) -> Option<&str> {
    let (path, _) = detail.split_once(':')?;
    path.ends_with(".rs").then_some(path)
}

/// Records which of `sighting.tool`'s findings opened, reopened, changed
/// severity or, where the publication measured their file fully, were
/// resolved.
pub(super) fn follow(store: &RunStore, sighting: &Sighting<'_>, seen: Vec<Seen>) -> Result<()> {
    let known = store
        .select::<Finding>(
            "project_id = ?1 AND tool = ?2",
            vec![
                Value::Text(sighting.project_id.into()),
                Value::Text(sighting.tool.into()),
            ],
        )?
        .into_iter()
        .map(|finding| (finding.finding_id.clone(), finding))
        .collect::<BTreeMap<_, _>>();
    let mut changes = Changes {
        sighting,
        digests: BTreeMap::new(),
        findings: Vec::new(),
        events: Vec::new(),
    };
    let mut reported = BTreeSet::new();
    for item in seen {
        if reported.insert(item.finding_id.clone()) {
            changes.report(known.get(&item.finding_id), item);
        }
    }
    known
        .values()
        .filter(|finding| {
            finding.status == finding_status::OPEN && !reported.contains(&finding.finding_id)
        })
        .filter(|finding| sighting.scope.shows_gone(finding))
        .for_each(|finding| changes.resolve(finding));
    store.upsert(&changes.findings, &[])?;
    store.upsert(&changes.events, &[])
}

/// Finding rows and events one sighting produces.
struct Changes<'a> {
    sighting: &'a Sighting<'a>,
    /// Content digests of the files read so far, by project-relative path.
    digests: BTreeMap<String, Option<String>>,
    findings: Vec<Finding>,
    events: Vec<FindingEvent>,
}

impl Changes<'_> {
    fn digest(&mut self, path: &str) -> Option<String> {
        let root = self.sighting.root;
        self.digests
            .entry(path.to_string())
            .or_insert_with(|| file_digest(&root.join(path)))
            .clone()
    }

    fn event(&mut self, finding_id: &str, kind: &str, severity: &str, resolution: Option<&str>) {
        let sighting = self.sighting;
        self.events.push(FindingEvent {
            project_id: sighting.project_id.into(),
            finding_id: finding_id.into(),
            run_id: sighting.run_id.into(),
            kind: kind.into(),
            severity: severity.into(),
            resolution: resolution.map(str::to_string),
            at: sighting.at.into(),
        });
    }

    /// A finding the publication reported, `previous` as last recorded.
    fn report(&mut self, previous: Option<&Finding>, item: Seen) {
        let kind = match previous {
            None => Some(event_kind::OPENED),
            Some(finding) if finding.status != finding_status::OPEN => Some(event_kind::REOPENED),
            Some(finding) if finding.severity != item.severity => {
                Some(event_kind::SEVERITY_CHANGED)
            }
            Some(_) => None,
        };
        if let Some(kind) = kind {
            self.event(&item.finding_id, kind, &item.severity, None);
        }
        let sighting = self.sighting;
        let (first_run_id, first_seen) = previous.map_or_else(
            || (sighting.run_id.into(), sighting.at.into()),
            |finding| (finding.first_run_id.clone(), finding.first_seen.clone()),
        );
        let path_digest = item.path.as_deref().and_then(|path| self.digest(path));
        self.findings.push(Finding {
            project_id: sighting.project_id.into(),
            path_digest,
            finding_id: item.finding_id,
            tool: sighting.tool.into(),
            rule_id: item.rule_id,
            severity: item.severity,
            path: item.path,
            line: item.line,
            module_key: item.module_key,
            message: item.message,
            identity_version: item.identity_version,
            status: finding_status::OPEN.into(),
            first_run_id,
            first_seen,
            last_run_id: sighting.run_id.into(),
            last_seen: sighting.at.into(),
            resolved_run_id: None,
            resolved_at: None,
            resolution: None,
            last_config_digest: sighting.config_digest.map(str::to_string),
            last_build: sighting.build.into(),
            scope: item.scope,
            policy_selected: Some(item.policy_selected),
        });
    }

    /// An open finding the publication no longer reports in a file it
    /// measured fully.
    fn resolve(&mut self, finding: &Finding) {
        let reason = self.resolution(finding);
        self.event(
            &finding.finding_id,
            event_kind::RESOLVED,
            &finding.severity,
            Some(reason),
        );
        self.findings.push(Finding {
            status: finding_status::RESOLVED.into(),
            resolved_run_id: Some(self.sighting.run_id.into()),
            resolved_at: Some(self.sighting.at.into()),
            resolution: Some(reason.into()),
            ..finding.clone()
        });
    }

    /// Why a finding is no longer reported. A lens or configuration change
    /// takes precedence over a source change, since either could explain it.
    fn resolution(&mut self, finding: &Finding) -> &'static str {
        let sighting = self.sighting;
        if let Some(path) = &finding.path
            && !sighting.root.join(path).exists()
        {
            return resolution::REMOVED;
        }
        if finding.last_build != sighting.build {
            return resolution::LENS_CHANGED;
        }
        if finding.last_config_digest.as_deref() != sighting.config_digest {
            return resolution::CONFIG_CHANGED;
        }
        match (&finding.path, &finding.path_digest) {
            (Some(path), Some(before)) if self.digest(path).as_ref() != Some(before) => {
                resolution::FIXED
            }
            _ => resolution::OTHER_CHANGE,
        }
    }
}

fn file_digest(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| format!("{:016x}", crate::util::fnv1a(crate::util::FNV_SEED, &bytes)))
}

#[cfg(test)]
mod tests {
    use super::{Scope, Seen, Sighting, follow};
    use crate::runs::schema::{Project, Run, SCHEMA};
    use crate::runs::store::RunStore;
    use anyhow::Result;

    fn seen(id: &str, path: &str, severity: &str) -> Seen {
        Seen {
            finding_id: id.into(),
            identity_version: "source-anchor-v1".into(),
            rule_id: "rust.reliability.unwrap".into(),
            severity: severity.into(),
            path: Some(path.into()),
            line: Some(1),
            module_key: None,
            message: "unwrap may panic".into(),
            scope: Some("production".into()),
            policy_selected: true,
        }
    }

    fn run(store: &RunStore, run_id: &str) -> Result<()> {
        store.upsert(
            &[Run {
                run_id: run_id.into(),
                project_id: Some("p".into()),
                ..Run::default()
            }],
            &[],
        )
    }

    #[test]
    fn findings_open_resolve_with_a_reason_and_reopen() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("src"))?;
        for file in ["a.rs", "b.rs", "c.rs", "e.rs"] {
            std::fs::write(root.join("src").join(file), "fn f() {}")?;
        }
        let store = RunStore::open(&directory.path().join("runs.db"), &SCHEMA)?.store;
        store.upsert(
            &[Project {
                project_id: "p".into(),
                name: "p".into(),
                root_commit: None,
                relative_root: None,
                path: "/".into(),
                first_seen: "t".into(),
                last_seen: "t".into(),
            }],
            &[],
        )?;
        let sight = |run_id: &str, build: &str, scope: Scope, items: Vec<Seen>| -> Result<()> {
            run(&store, run_id)?;
            let sighting = Sighting {
                project_id: "p",
                root: &root,
                tool: "reliability",
                run_id,
                at: run_id,
                build,
                config_digest: Some("config"),
                scope,
            };
            follow(&store, &sighting, items)
        };
        let pathless = Seen {
            path: None,
            ..seen("F", "", "warning")
        };
        let gap = |detail: &str| vec![("unsupported".to_string(), detail.to_string())];
        sight(
            "r1",
            "b1",
            Scope::Everywhere,
            vec![
                seen("A", "src/a.rs", "warning"),
                seen("B", "src/b.rs", "warning"),
                seen("C", "src/c.rs", "warning"),
                seen("D", "src/a.rs", "warning"),
                seen("E", "src/e.rs", "warning"),
                pathless.clone(),
            ],
        )?;
        std::fs::write(root.join("src/b.rs"), "fn f() -> u8 { 1 }")?;
        std::fs::remove_file(root.join("src/c.rs"))?;
        sight(
            "r2",
            "b1",
            Scope::Everywhere,
            vec![
                seen("A", "src/a.rs", "warning"),
                seen("E", "src/e.rs", "warning"),
                pathless,
            ],
        )?;
        // A partial run resolves findings only in the files it measured
        // fully: E, but not A in the partial a.rs, nor F, which has no file.
        let partial = Scope::of(Some(false), &gap("src/a.rs:3: unexpanded macro"));
        sight("r3", "b1", partial, Vec::new())?;
        // A gap that names no file leaves nothing resolvable.
        let nowhere = Scope::of(Some(false), &gap("3 files used path-based identity"));
        sight("r3b", "b1", nowhere, Vec::new())?;
        sight(
            "r4",
            "b1",
            Scope::Everywhere,
            vec![
                seen("A", "src/a.rs", "warning"),
                seen("B", "src/b.rs", "warning"),
            ],
        )?;
        sight(
            "r5",
            "b2",
            Scope::Everywhere,
            vec![seen("B", "src/b.rs", "error")],
        )?;

        let state = store.query_json(
            "SELECT finding_id, status, resolution, first_run_id, last_run_id, severity \
             FROM finding ORDER BY finding_id",
        )?;
        let state = state
            .iter()
            .map(|row| {
                format!(
                    "{} {} {} {}..{} {}",
                    row["finding_id"].as_str().unwrap_or_default(),
                    row["status"].as_str().unwrap_or_default(),
                    row["resolution"].as_str().unwrap_or("-"),
                    row["first_run_id"].as_str().unwrap_or_default(),
                    row["last_run_id"].as_str().unwrap_or_default(),
                    row["severity"].as_str().unwrap_or_default(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            state,
            [
                "A resolved lens-changed r1..r4 warning",
                "B open - r1..r5 error",
                "C resolved removed r1..r1 warning",
                "D resolved other-change r1..r1 warning",
                "E resolved other-change r1..r2 warning",
                "F resolved other-change r1..r2 warning",
            ]
        );
        let events = store.query_json(
            "SELECT finding_id || ':' || run_id || ':' || kind || ':' || COALESCE(resolution, '') AS e \
             FROM finding_event WHERE finding_id = 'B' ORDER BY run_id",
        )?;
        let events = events
            .iter()
            .filter_map(|row| row["e"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            events,
            [
                "B:r1:opened:",
                "B:r2:resolved:fixed",
                "B:r4:reopened:",
                "B:r5:severity-changed:"
            ]
        );
        let resolved_in = store.query_json(
            "SELECT finding_id || ':' || resolved_run_id AS e FROM finding \
             WHERE finding_id IN ('E', 'F') ORDER BY finding_id",
        )?;
        let resolved_in = resolved_in
            .iter()
            .filter_map(|row| row["e"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(resolved_in, ["E:r3", "F:r4"]);
        Ok(())
    }

    #[test]
    fn a_partial_publication_covers_the_files_its_gaps_do_not_name() {
        let gaps = |details: &[&str]| {
            details
                .iter()
                .map(|detail| ("unsupported".to_string(), detail.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(Scope::of(Some(true), &gaps(&["x"])), Scope::Everywhere);
        assert_eq!(Scope::of(None, &[]), Scope::Nowhere);
        assert_eq!(
            Scope::of(Some(false), &[]),
            Scope::Nowhere,
            "partial for an unrecorded reason"
        );
        assert_eq!(
            Scope::of(
                Some(false),
                &gaps(&["src/a.rs: helper lacks counts", "src/b.rs:12: macro"])
            ),
            Scope::Except(["src/a.rs".to_string(), "src/b.rs".to_string()].into())
        );
        assert_eq!(
            Scope::of(
                Some(false),
                &gaps(&[
                    "src/a.rs: macro",
                    "semantic identity is incomplete: 3 references"
                ])
            ),
            Scope::Nowhere
        );
    }
}
