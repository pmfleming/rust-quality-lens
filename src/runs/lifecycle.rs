//! Following a project's findings across runs: when each was first reported,
//! when it stopped being reported and what had changed by then.
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use turso::Value;

use super::schema::{Finding, FindingEvent};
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
    /// Only a complete publication shows that a finding is gone.
    pub(super) complete: bool,
}

/// Records which of `sighting.tool`'s findings opened, reopened, changed
/// severity or, for a complete publication, were resolved.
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
    let mut digests = BTreeMap::<String, Option<String>>::new();
    let mut digest = |path: &str| {
        digests
            .entry(path.to_string())
            .or_insert_with(|| file_digest(&sighting.root.join(path)))
            .clone()
    };
    let mut findings = Vec::new();
    let mut events = Vec::new();
    let mut reported = BTreeSet::new();
    for item in seen {
        if !reported.insert(item.finding_id.clone()) {
            continue;
        }
        let previous = known.get(&item.finding_id);
        let kind = match previous {
            None => Some("opened"),
            Some(finding) if finding.status != "open" => Some("reopened"),
            Some(finding) if finding.severity != item.severity => Some("severity_changed"),
            Some(_) => None,
        };
        if let Some(kind) = kind {
            events.push(event(
                sighting,
                &item.finding_id,
                kind,
                &item.severity,
                None,
            ));
        }
        findings.push(Finding {
            project_id: sighting.project_id.into(),
            path_digest: item.path.as_deref().and_then(&mut digest),
            finding_id: item.finding_id,
            tool: sighting.tool.into(),
            rule_id: item.rule_id,
            severity: item.severity,
            path: item.path,
            line: item.line,
            module_key: item.module_key,
            message: item.message,
            identity_version: item.identity_version,
            status: "open".into(),
            first_run_id: previous.map_or_else(
                || sighting.run_id.into(),
                |finding| finding.first_run_id.clone(),
            ),
            first_seen: previous
                .map_or_else(|| sighting.at.into(), |finding| finding.first_seen.clone()),
            last_run_id: sighting.run_id.into(),
            last_seen: sighting.at.into(),
            resolved_run_id: None,
            resolved_at: None,
            resolution: None,
            last_config_digest: sighting.config_digest.map(str::to_string),
            last_build: sighting.build.into(),
        });
    }
    if sighting.complete {
        for (id, finding) in &known {
            if finding.status != "open" || reported.contains(id) {
                continue;
            }
            let reason = resolution(finding, sighting, &mut digest);
            events.push(event(
                sighting,
                id,
                "resolved",
                &finding.severity,
                Some(reason),
            ));
            findings.push(Finding {
                status: "resolved".into(),
                resolved_run_id: Some(sighting.run_id.into()),
                resolved_at: Some(sighting.at.into()),
                resolution: Some(reason.into()),
                ..finding.clone()
            });
        }
    }
    store.upsert(&findings, &[])?;
    store.upsert(&events, &[])
}

fn event(
    sighting: &Sighting<'_>,
    finding_id: &str,
    kind: &str,
    severity: &str,
    resolution: Option<&str>,
) -> FindingEvent {
    FindingEvent {
        project_id: sighting.project_id.into(),
        finding_id: finding_id.into(),
        run_id: sighting.run_id.into(),
        kind: kind.into(),
        severity: severity.into(),
        resolution: resolution.map(str::to_string),
        at: sighting.at.into(),
    }
}

/// Why a finding is no longer reported. A lens or configuration change
/// takes precedence over a source change, since either could explain it.
fn resolution(
    finding: &Finding,
    sighting: &Sighting<'_>,
    digest: &mut impl FnMut(&str) -> Option<String>,
) -> &'static str {
    if let Some(path) = &finding.path
        && !sighting.root.join(path).exists()
    {
        return "removed";
    }
    if finding.last_build != sighting.build {
        return "lens_changed";
    }
    if finding.last_config_digest.as_deref() != sighting.config_digest {
        return "config_changed";
    }
    match (&finding.path, &finding.path_digest) {
        (Some(path), Some(before)) if digest(path).as_ref() != Some(before) => "fixed",
        _ => "other_change",
    }
}

fn file_digest(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| format!("{:016x}", crate::util::fnv1a(crate::util::FNV_SEED, &bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::schema::{Project, Run, SCHEMA};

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
        }
    }

    fn run(store: &RunStore, run_id: &str) -> Result<()> {
        store.upsert(
            &[Run {
                run_id: run_id.into(),
                parent_run_id: None,
                project_id: Some("p".into()),
                command: "measure".into(),
                arguments: String::new(),
                working_directory: "/".into(),
                started_at: run_id.into(),
                ended_at: None,
                duration_ms: None,
                status: "succeeded".into(),
                error: None,
                rqlens_version: "0".into(),
                rqlens_build: "b".into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                host: None,
                pid: 1,
                project_root: None,
                revision: None,
                dirty: None,
            }],
            &[],
        )
    }

    #[test]
    fn findings_open_resolve_with_a_reason_and_reopen() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("src"))?;
        for file in ["a.rs", "b.rs", "c.rs"] {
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
        let sight = |run_id: &str, build: &str, complete: bool, items: Vec<Seen>| -> Result<()> {
            run(&store, run_id)?;
            let sighting = Sighting {
                project_id: "p",
                root: &root,
                tool: "reliability",
                run_id,
                at: run_id,
                build,
                config_digest: Some("config"),
                complete,
            };
            follow(&store, &sighting, items)
        };
        sight(
            "r1",
            "b1",
            true,
            vec![
                seen("A", "src/a.rs", "warning"),
                seen("B", "src/b.rs", "warning"),
                seen("C", "src/c.rs", "warning"),
                seen("D", "src/a.rs", "warning"),
            ],
        )?;
        std::fs::write(root.join("src/b.rs"), "fn f() -> u8 { 1 }")?;
        std::fs::remove_file(root.join("src/c.rs"))?;
        sight("r2", "b1", true, vec![seen("A", "src/a.rs", "warning")])?;
        // A partial run cannot show that A is gone.
        sight("r3", "b1", false, Vec::new())?;
        sight(
            "r4",
            "b1",
            true,
            vec![
                seen("A", "src/a.rs", "warning"),
                seen("B", "src/b.rs", "warning"),
            ],
        )?;
        sight("r5", "b2", true, vec![seen("B", "src/b.rs", "error")])?;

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
                "A resolved lens_changed r1..r4 warning",
                "B open - r1..r5 error",
                "C resolved removed r1..r1 warning",
                "D resolved other_change r1..r1 warning",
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
                "B:r5:severity_changed:"
            ]
        );
        Ok(())
    }
}
