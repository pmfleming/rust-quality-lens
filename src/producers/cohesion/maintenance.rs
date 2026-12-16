//! Recent ownership and temporal coupling; independent of calibrated risk.
use crate::{
    command_runner::checked_output,
    config::{HistoryConfig, LensConfig},
    facts::ModuleGraph,
    schema::{CoChange, MaintenanceWindow, ModuleAuthor, ModuleOwnership, PreviousOwnerActivity},
    util::{project_relative_path, round2},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// Bounded Git maintenance evidence for the current measured modules.
#[derive(Default)]
pub(super) struct Maintenance {
    pub(super) windows: Vec<MaintenanceWindow>,
    pub(super) ownership: Vec<ModuleOwnership>,
    pub(super) authors: Vec<ModuleAuthor>,
    pub(super) pairs: Vec<CoChange>,
    pub(super) previous_owners: Vec<PreviousOwnerActivity>,
    pub(super) confidence: Value,
}

pub(super) fn produce(config: &LensConfig, graph: &ModuleGraph) -> Maintenance {
    collect(config, graph).unwrap_or_else(|error| Maintenance {
        confidence: confidence(&[error.to_string()]),
        ..Maintenance::default()
    })
}

fn confidence(reasons: &[String]) -> Value {
    crate::measurement::evidence_confidence(
        "bounded_git_maintenance_history",
        &["git_history", "current_module_paths"],
        reasons,
        &[],
    )
}

fn git(config: &LensConfig, args: &[String]) -> Result<String> {
    let mut command = std::process::Command::new("git");
    command.args(args).current_dir(&config.project_root);
    Ok(checked_output(
        &mut command,
        Duration::from_secs(config.verification.timeout_seconds),
    )?
    .stdout)
}

pub(super) fn churn(config: &LensConfig, graph: &ModuleGraph) -> Result<BTreeMap<String, u64>> {
    let text = git(
        config,
        &[
            "log",
            "--numstat",
            "-z",
            "--format=",
            "--no-renames",
            "--relative",
        ]
        .map(str::to_string),
    )?;
    let paths: BTreeSet<_> = graph
        .modules
        .values()
        .map(|module| project_relative_path(&config.project_root, &module.path))
        .collect();
    measured_churn(&text, &paths)
}

fn measured_churn(text: &str, paths: &BTreeSet<String>) -> Result<BTreeMap<String, u64>> {
    let mut changes = BTreeMap::new();
    for row in text.split('\0').filter(|row| !row.is_empty()) {
        let mut fields = row.splitn(3, '\t');
        let added = fields.next().context("missing added lines")?;
        let deleted = fields.next().context("missing deleted lines")?;
        let path = fields.next().context("missing numstat path")?;
        if paths.contains(path) {
            *changes.entry(path.to_string()).or_default() +=
                added.parse::<u64>()? + deleted.parse::<u64>()?;
        }
    }
    Ok(changes)
}

fn collect(config: &LensConfig, graph: &ModuleGraph) -> Result<Maintenance> {
    let head = git(
        config,
        &[
            "show".into(),
            "-s".into(),
            "--format=%H%n%ct".into(),
            "HEAD".into(),
        ],
    )?;
    let (revision, timestamp) = head
        .trim()
        .split_once('\n')
        .context("invalid Git HEAD timestamp")?;
    let end: i64 = timestamp.parse()?;
    let seconds = i64::from(config.history.window_days) * 86400;
    let start = end - 2 * seconds;
    let text = git(
        config,
        &[
            "log".into(),
            "--no-merges".into(),
            "--no-renames".into(),
            "--root".into(),
            "--format=%x00%H%x00%ae%x00%ct%x00".into(),
            "--relative".into(),
            "--name-only".into(),
            "-z".into(),
            format!("--since-as-filter=@{start}"),
            revision.into(),
            "--".into(),
        ],
    )?;
    let shallow = git(
        config,
        &["rev-parse".into(), "--is-shallow-repository".into()],
    )?;
    let commits = parse_log(&text)?;
    let mut maintenance = analyze(&commits, graph, config, end);
    let reasons = if shallow.trim() == "true" {
        vec!["shallow Git history may omit observations".into()]
    } else {
        Vec::new()
    };
    maintenance.confidence = confidence(&reasons);
    for window in &mut maintenance.windows {
        window.head = Some(revision.to_string());
    }
    Ok(maintenance)
}

#[derive(Debug)]
struct Commit {
    author: String,
    timestamp: i64,
    paths: Vec<String>,
}

fn parse_log(text: &str) -> Result<Vec<Commit>> {
    let mut tokens = text.split('\0').peekable();
    let mut commits = Vec::new();
    while let Some(hash) = tokens.next() {
        if hash.is_empty() {
            continue;
        }
        ensure!(
            hash.len() >= 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid NUL-delimited Git commit header"
        );
        let author = tokens
            .next()
            .filter(|s| !s.is_empty())
            .context("missing Git author")?
            .to_string();
        let timestamp = tokens.next().context("missing Git timestamp")?.parse()?;
        ensure!(tokens.next() == Some(""), "missing Git header separator");
        let paths = commit_paths(&mut tokens)?;
        commits.push(Commit {
            author,
            timestamp,
            paths,
        });
    }
    Ok(commits)
}

fn commit_paths<'a>(
    tokens: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    while tokens.peek().is_some_and(|path| !path.is_empty()) {
        let path = tokens.next().context("missing Git path")?;
        let path = if paths.is_empty() {
            path.strip_prefix('\n').unwrap_or(path)
        } else {
            path
        };
        ensure!(!path.is_empty(), "empty Git path");
        paths.push(path.to_string());
    }
    Ok(paths)
}

#[derive(Default)]
struct Window {
    commits: usize,
    excluded_large_commits: usize,
    module_authors: BTreeMap<String, BTreeMap<String, usize>>,
    author_last_seen: BTreeMap<String, i64>,
    pairs: BTreeMap<(String, String), usize>,
    changed_modules: Vec<usize>,
}

fn excluded(path: &str, config: &HistoryConfig) -> bool {
    config.exclude_paths.iter().any(|prefix| {
        let prefix = prefix.trim_end_matches('/');
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn analyze(commits: &[Commit], graph: &ModuleGraph, config: &LensConfig, end: i64) -> Maintenance {
    let seconds = i64::from(config.history.window_days) * 86400;
    let mut by_path: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for module in graph.modules.values() {
        by_path
            .entry(project_relative_path(&config.project_root, &module.path))
            .or_default()
            .insert(module.key.clone());
    }
    let (recent, previous) = collect_windows(commits, config, &by_path, end);
    let mut maintenance = Maintenance::default();
    for (name, window, start) in [
        ("recent", &recent, end - seconds),
        ("previous", &previous, end - 2 * seconds),
    ] {
        window_report(name, window, graph, &mut maintenance);
        let mut sizes = window.changed_modules.clone();
        sizes.sort();
        maintenance.windows.push(MaintenanceWindow {
            window: name.into(),
            head: None,
            start_timestamp: start,
            end_timestamp: start + seconds,
            days_per_window: u64::from(config.history.window_days),
            eligible_commits: window.commits,
            excluded_large_commits: window.excluded_large_commits,
            mean_modules_per_commit: (!sizes.is_empty())
                .then(|| round2(sizes.iter().sum::<usize>() as f64 / sizes.len() as f64)),
            median_modules_per_commit: median(&sizes),
            max_modules_per_commit: sizes.last().copied(),
        });
    }
    maintenance.previous_owners = previous
        .module_authors
        .iter()
        .filter_map(|(module, authors)| {
            let (author, _) = primary_author(authors)?;
            Some(PreviousOwnerActivity {
                module_id: module.clone(),
                previous_primary_author: author.clone(),
                observed_in_recent_measured_history: recent.author_last_seen.contains_key(author),
                last_recent_commit_timestamp: recent.author_last_seen.get(author).copied(),
            })
        })
        .collect();
    maintenance
}

fn collect_windows(
    commits: &[Commit],
    config: &LensConfig,
    by_path: &BTreeMap<String, BTreeSet<String>>,
    end: i64,
) -> (Window, Window) {
    let seconds = i64::from(config.history.window_days) * 86400;
    let mut recent = Window::default();
    let mut previous = Window::default();
    for commit in commits
        .iter()
        .filter(|commit| commit.timestamp <= end && commit.timestamp > end - 2 * seconds)
    {
        let window = if commit.timestamp > end - seconds {
            &mut recent
        } else {
            &mut previous
        };
        // Count every file before exclusions so bulk changes cannot appear narrow.
        if commit.paths.len() > config.history.max_commit_files {
            window.excluded_large_commits += 1;
            continue;
        }
        let modules: BTreeSet<_> = commit
            .paths
            .iter()
            .filter(|path| !excluded(path, &config.history))
            .filter_map(|path| by_path.get(path))
            .flatten()
            .cloned()
            .collect();
        if !modules.is_empty() {
            window.record(commit, modules);
        }
    }
    (recent, previous)
}

impl Window {
    fn record(&mut self, commit: &Commit, modules: BTreeSet<String>) {
        self.commits += 1;
        self.changed_modules.push(modules.len());
        self.author_last_seen
            .entry(commit.author.clone())
            .and_modify(|time| *time = (*time).max(commit.timestamp))
            .or_insert(commit.timestamp);
        for (index, module) in modules.iter().enumerate() {
            *self
                .module_authors
                .entry(module.clone())
                .or_default()
                .entry(commit.author.clone())
                .or_default() += 1;
            for other in modules.iter().skip(index + 1) {
                *self
                    .pairs
                    .entry((module.clone(), other.clone()))
                    .or_default() += 1;
            }
        }
    }

    /// How often modules `a` and `b` changed together in this window, given
    /// each module's own commit count in `totals`.
    fn co_change(
        &self,
        name: &str,
        (a, b): &(String, String),
        count: usize,
        totals: &BTreeMap<&String, usize>,
        graph: &ModuleGraph,
    ) -> CoChange {
        let (a_count, b_count) = (totals[a], totals[b]);
        CoChange {
            window: name.into(),
            module_a: a.clone(),
            module_b: b.clone(),
            cochange_commits: count,
            support_percent: percent(count, self.commits),
            b_given_a_percent: percent(count, a_count),
            a_given_b_percent: percent(count, b_count),
            lift: round2(count as f64 * self.commits as f64 / (a_count * b_count) as f64),
            observed_static_dependency: linked(graph, a, b),
        }
    }
}

fn primary_author(authors: &BTreeMap<String, usize>) -> Option<(&String, &usize)> {
    // BTree iteration makes ties deterministic (first lexicographic email wins).
    authors
        .iter()
        .max_by(|(a, ac), (b, bc)| ac.cmp(bc).then_with(|| b.cmp(a)))
}

fn window_report(name: &str, window: &Window, graph: &ModuleGraph, output: &mut Maintenance) {
    let totals: BTreeMap<_, usize> = window
        .module_authors
        .iter()
        .map(|(module, authors)| (module, authors.values().sum()))
        .collect();
    for (module, authors) in &window.module_authors {
        let total = totals[module];
        output
            .ownership
            .push(ownership(name, module, authors, total));
        output
            .authors
            .extend(authors.iter().map(|(author, commits)| ModuleAuthor {
                window: name.into(),
                module_id: module.clone(),
                author: author.clone(),
                commits: *commits,
            }));
    }
    for (pair, count) in &window.pairs {
        let pair = window.co_change(name, pair, *count, &totals, graph);
        output.pairs.push(pair);
    }
}

/// How concentrated one module's commits in a window are among its authors.
fn ownership(
    window: &str,
    module: &str,
    authors: &BTreeMap<String, usize>,
    total: usize,
) -> ModuleOwnership {
    let shares = authors
        .values()
        .map(|count| *count as f64 / total as f64)
        .collect::<Vec<_>>();
    let primary = primary_author(authors);
    ModuleOwnership {
        window: window.into(),
        module_id: module.into(),
        commit_count: total,
        contributor_count: authors.len(),
        primary_author: primary.map(|(author, _)| author.clone()),
        largest_contributor_share_percent: primary.map(|(_, count)| percent(*count, total)),
        concentration_hhi: round2(shares.iter().map(|p| p * p).sum()),
        contribution_entropy_bits: round2(shares.iter().map(|p| -p * p.log2()).sum()),
    }
}

/// `part` as a percentage of `whole`, to two decimals.
fn percent(part: usize, whole: usize) -> f64 {
    round2(100.0 * part as f64 / whole as f64)
}

/// Whether either module statically depends on the other.
fn linked(graph: &ModuleGraph, a: &String, b: &String) -> bool {
    let depends = |from: &String, to: &String| {
        graph
            .dependencies
            .get(from)
            .is_some_and(|targets| targets.contains(to))
    };
    depends(a, b) || depends(b, a)
}

fn median(values: &[usize]) -> Option<f64> {
    if values.is_empty() {
        None
    } else {
        Some((values[(values.len() - 1) / 2] + values[values.len() / 2]) as f64 / 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{Commit, analyze, excluded, git, measured_churn, parse_log, produce};
    use crate::{
        config::LensConfig,
        facts::{FileFacts, module_graph},
    };
    use anyhow::{Context, Result};
    #[test]
    fn known_history_has_exact_ownership_and_pairwise_probabilities() {
        let mut config = LensConfig::test_config("history", std::path::Path::new("/project"));
        config.history.window_days = 1;
        config.history.max_commit_files = 2;
        config.history.exclude_paths = vec!["src/generated".into()];
        let graph = module_graph(&[
            FileFacts::test_fact("/project/src/a.rs", "a"),
            FileFacts::test_fact("/project/src/b.rs", "b"),
        ]);
        let commit = |author: &str, timestamp, paths: &[&str]| Commit {
            author: author.into(),
            timestamp,
            paths: paths.iter().map(|s| s.to_string()).collect(),
        };
        let commits = vec![
            commit("ada", 200000, &["src/a.rs", "src/b.rs"]),
            commit("ada", 199999, &["src/a.rs", "src/b.rs"]),
            commit("bob", 199998, &["src/a.rs"]),
            commit("bob", 199997, &["src/b.rs"]),
            commit("old", 100000, &["src/a.rs"]),
            commit("bulk", 199999, &["src/a.rs", "src/b.rs", "README.md"]),
        ];
        let report = analyze(&commits, &graph, &config, 200000);
        let recent = &report.windows[0];
        assert_eq!(recent.window, "recent");
        assert_eq!(recent.eligible_commits, 4);
        assert_eq!(recent.excluded_large_commits, 1);
        assert_eq!(recent.median_modules_per_commit, Some(1.5));
        assert_eq!(
            report.ownership[0].largest_contributor_share_percent,
            Some(66.67)
        );
        let pair = &report.pairs[0];
        assert_eq!(pair.window, "recent");
        assert_eq!(pair.support_percent, 50.0);
        assert_eq!(pair.b_given_a_percent, 66.67);
        assert_eq!(pair.lift, 0.89);
        assert!(!report.previous_owners[0].observed_in_recent_measured_history);
        assert!(excluded("src/generated/x.rs", &config.history));
        assert!(!excluded("src/generated_extra/x.rs", &config.history));
    }
    #[test]
    fn nul_paths_and_empty_history_do_not_invent_ownership() -> Result<()> {
        let paths = ["src/a.rs".into(), "src/with\nnewline.rs".into()]
            .into_iter()
            .collect();
        let changes = measured_churn("1\t2\tsrc/a.rs\0", &paths)?;
        assert_eq!(changes["src/a.rs"], 3);
        assert_eq!(measured_churn("1000\t0\tREADME.md\0", &paths)?.len(), 0);
        assert_eq!(
            measured_churn("1\t0\tsrc/with\nnewline.rs\0", &paths)?["src/with\nnewline.rs"],
            1
        );
        assert!(measured_churn("broken", &paths).is_err());
        let header = format!(
            "\0{}\0ada\0{}\0\0\nsrc/with\nnewline.rs\0\0{}\0bob\0{}\0\0",
            "a".repeat(40),
            200000,
            "b".repeat(40),
            199999
        );
        let commits = parse_log(&header)?;
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].paths, ["src/with\nnewline.rs"]);
        assert!(commits[1].paths.is_empty());
        assert!(parse_log("malformed").is_err());
        let config = LensConfig::test_config("empty", std::path::Path::new("/project"));
        let report = analyze(&[], &module_graph(&[]), &config, 200000);
        assert!(report.windows[0].mean_modules_per_commit.is_none());
        Ok(())
    }
    #[test]
    fn live_git_history_and_shallow_confidence() -> Result<()> {
        let root = tempfile::tempdir()?;
        let config = LensConfig::test_config("git", root.path());
        git(&config, &["init".into(), "-q".into()])?;
        std::fs::create_dir(root.path().join("src"))?;
        std::fs::write(root.path().join("src/a.rs"), "pub fn a() {}")?;
        git(&config, &["add".into(), ".".into()])?;
        git(
            &config,
            &[
                "-c".into(),
                "user.name=Ada".into(),
                "-c".into(),
                "user.email=ada@example.test".into(),
                "commit".into(),
                "-qm".into(),
                "initial".into(),
            ],
        )?;
        let graph = module_graph(&[FileFacts::test_fact(
            root.path()
                .join("src/a.rs")
                .to_str()
                .context("UTF-8 path")?,
            "a",
        )]);
        let report = produce(&config, &graph);
        assert_eq!(report.confidence["complete"], true, "{}", report.confidence);
        assert_eq!(report.windows[0].eligible_commits, 1);
        let head = git(&config, &["rev-parse".into(), "HEAD".into()])?;
        std::fs::write(root.path().join(".git/shallow"), head)?;
        assert_eq!(produce(&config, &graph).confidence["complete"], false);
        Ok(())
    }
}
