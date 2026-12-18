use anyhow::{Result, bail};
use serde_json::Value;
use std::path::Path;

use crate::config::LensConfig;
use crate::fingerprint::InputFiles;
use crate::toolchain::ToolchainSnapshot;
use crate::util::normalize_slashes;

/// Most changed files an input-change error and run history name; the rest
/// are counted.
const LISTED_CHANGES: usize = 20;

pub(crate) struct InputSnapshot {
    pub(crate) fingerprint: Value,
    pub(crate) toolchain: ToolchainSnapshot,
    /// The digest of the source inputs alone, when every one was read.
    sources: Option<String>,
    /// Each source and helper input file's own digest, to name what changed.
    files: InputFiles,
}

impl InputSnapshot {
    pub(crate) fn capture(config: &LensConfig) -> Self {
        let _fingerprinting = crate::runs::phase("fingerprint");
        Self::observe(config)
    }

    fn observe(config: &LensConfig) -> Self {
        let toolchain = crate::toolchain::snapshot(&config.project_root);
        let mut files = InputFiles::new();
        let observed =
            crate::fingerprint::project_with_toolchain(config, &toolchain, Some(&mut files));
        Self {
            fingerprint: observed.fingerprint,
            toolchain,
            sources: observed.sources,
            files,
        }
    }

    /// A snapshot known only by its fingerprint, such as one an imported
    /// report records, with the toolchain at `root` now; it cannot name
    /// changed files.
    pub(crate) fn recorded(fingerprint: Value, root: &Path) -> Self {
        Self {
            fingerprint,
            toolchain: crate::toolchain::snapshot(root),
            sources: None,
            files: InputFiles::new(),
        }
    }

    /// The digest of the source inputs alone, as `LensConfig::source_fingerprint`
    /// computes it, when every one was read.
    pub(crate) fn sources(&self) -> Option<&str> {
        self.sources.as_deref()
    }

    /// Each source and helper input file's own digest, as read for this
    /// snapshot; `None` for a file that could not be read.
    pub(crate) fn files(&self) -> &InputFiles {
        &self.files
    }

    /// Runs `child`, an expensive child process whose result is published
    /// only if the inputs stay unchanged, between two checks: a change made
    /// before stops the run before `child` starts, and a change made while
    /// it ran stops the run as soon as it ends. `checkpoints` name the two
    /// checks. The check before publishing still follows.
    pub(crate) fn around<T>(
        &self,
        config: &LensConfig,
        checkpoints: [&'static str; 2],
        child: impl FnOnce() -> T,
    ) -> Result<T> {
        let [before, after] = checkpoints;
        self.ensure_unchanged(config, before)?;
        let value = child();
        self.ensure_unchanged(config, after)?;
        Ok(value)
    }

    /// The digest of the fingerprint when it is complete: what identifies
    /// these inputs to a command observation that other runs in this process
    /// may share (`command_runner::run_shared`).
    pub(crate) fn complete_digest(&self) -> Option<&str> {
        let complete = self.fingerprint["complete"] == true;
        self.fingerprint["digest"].as_str().filter(|_| complete)
    }

    /// Fails unless the inputs still match the snapshot, naming the files
    /// that were added, removed or modified. `checkpoint` says where the run
    /// is, such as `before publishing`.
    pub(crate) fn ensure_unchanged(&self, config: &LensConfig, checkpoint: &str) -> Result<()> {
        let mut computing = crate::runs::phase("fingerprint-recheck");
        computing.detail(checkpoint);
        let current = Self::observe(config);
        drop(computing);
        // Stable incomplete inputs are still useful partial evidence. A change
        // in either contents or observability must never be certified instead.
        if current.fingerprint == self.fingerprint {
            return Ok(());
        }
        let changes = FileChanges::between(&self.files, &current.files, &config.project_root);
        crate::runs::inputs_changed(checkpoint, changes.listed());
        bail!(
            "quality inputs changed during measurement; results were not published, rerun against stable inputs; detected {checkpoint}; changed components: {}{}",
            changed_components(&self.fingerprint, &current.fingerprint),
            changes.describe()
        )
    }
}

fn changed_components(before: &Value, after: &Value) -> String {
    [
        "source_digest",
        "helper_digest",
        "config_digest",
        "file_count",
        "git",
        "toolchain",
        "complete",
        "read_errors",
        "algorithm",
    ]
    .into_iter()
    .filter(|key| before[*key] != after[*key])
    .map(|key| format!("{key}: {} -> {}", before[key], after[key]))
    .collect::<Vec<_>>()
    .join("; ")
}

/// Input files that differ between two snapshots, each list sorted by path.
/// Paths are relative to the project when inside it.
#[derive(Debug, Default, PartialEq)]
struct FileChanges {
    added: Vec<String>,
    removed: Vec<String>,
    modified: Vec<String>,
}

impl FileChanges {
    fn between(before: &InputFiles, after: &InputFiles, root: &Path) -> Self {
        let shown = |path: &Path| normalize_slashes(path.strip_prefix(root).unwrap_or(path));
        let mut changes = Self::default();
        for (path, digest) in before {
            match after.get(path) {
                None => changes.removed.push(shown(path)),
                Some(now) if now != digest => changes.modified.push(shown(path)),
                Some(_) => {}
            }
        }
        let added = after.keys().filter(|path| !before.contains_key(*path));
        changes.added = added.map(|path| shown(path)).collect();
        changes
    }

    /// At most [`LISTED_CHANGES`] of them as (change, path): added first,
    /// then removed, then modified.
    fn listed(&self) -> Vec<(&'static str, String)> {
        let kinds = [
            ("added", &self.added),
            ("removed", &self.removed),
            ("modified", &self.modified),
        ];
        let all = kinds
            .into_iter()
            .flat_map(|(kind, paths)| paths.iter().map(move |path| (kind, path.clone())));
        all.take(LISTED_CHANGES).collect()
    }

    /// `; changed files (…): added a, modified b, and 3 more`, or nothing
    /// when no file changed (only Git state, the toolchain or settings).
    fn describe(&self) -> String {
        let total = self.added.len() + self.removed.len() + self.modified.len();
        if total == 0 {
            return String::new();
        }
        let listed = self.listed();
        let mut names = listed
            .iter()
            .map(|(kind, path)| format!("{kind} {path}"))
            .collect::<Vec<_>>();
        if total > listed.len() {
            names.push(format!("and {} more", total - listed.len()));
        }
        format!(
            "; changed files ({} added, {} removed, {} modified): {}{}",
            self.added.len(),
            self.removed.len(),
            self.modified.len(),
            names.join(", "),
            self.lockfile_note()
        )
    }

    /// For added `Cargo.lock` files, that the run's own Cargo probably wrote
    /// them and that the next run starts with them: rqlens writes those of
    /// local path packages before its snapshot, but a package resolved only
    /// later (another project, dependencies missing offline) may get one
    /// from Cargo or rust-analyzer mid-run.
    fn lockfile_note(&self) -> &'static str {
        let lockfile = |path: &String| path == "Cargo.lock" || path.ends_with("/Cargo.lock");
        if self.added.iter().any(lockfile) {
            "; an added Cargo.lock is most likely a lockfile Cargo wrote during this run for a \
             package that had none, and running again will find it in place"
        } else {
            ""
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileChanges, InputSnapshot};
    use crate::config::LensConfig;
    use crate::fingerprint::InputFiles;
    use anyhow::Result;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn snapshot_detects_mid_run_edits_and_explicit_non_rust_inputs() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::create_dir(root.path().join("assets"))?;
        let source = root.path().join("src/lib.rs");
        fs::write(&source, "pub fn before() {}")?;
        let asset = root.path().join("assets/schema.json");
        fs::write(&asset, "before")?;
        let path = root.path().join("rqlens.toml");
        fs::write(
            &path,
            "source_roots = [\"src\"]\nfingerprint_inputs = [\"assets\"]\n",
        )?;
        let config = LensConfig::load(Some(path))?;
        for (path, name) in [(&source, "src/lib.rs"), (&asset, "assets/schema.json")] {
            let snapshot = InputSnapshot::capture(&config);
            snapshot.ensure_unchanged(&config, "test")?;
            crate::util::write_preserving_mtime(
                path,
                fs::read_to_string(path)?.replace("before", "after_"),
            )?;
            let error = format!(
                "{:#}",
                snapshot
                    .ensure_unchanged(&config, "test")
                    .err()
                    .unwrap_or_else(|| anyhow::anyhow!("no error"))
            );
            assert!(error.contains("source_digest"), "{error}");
            assert!(
                error.contains(&format!("0 added, 0 removed, 1 modified): modified {name}")),
                "{error}"
            );
        }
        let mut missing = config.clone();
        missing.fingerprint_inputs.push(
            root.path()
                .join("missing.json")
                .to_string_lossy()
                .into_owned(),
        );
        let snapshot = InputSnapshot::capture(&missing);
        assert_eq!(snapshot.fingerprint["complete"], false);
        snapshot.ensure_unchanged(&missing, "test")?;
        Ok(())
    }

    #[test]
    fn long_change_lists_are_bounded_and_count_the_rest() {
        let root = Path::new("/project");
        let file = |name: String, digest: u64| (root.join(name), Some(digest));
        let before = (0..30)
            .map(|n| file(format!("src/{n:02}.rs"), 1))
            .collect::<InputFiles>();
        let mut after = before.clone();
        after.extend((0..25).map(|n| file(format!("gen/{n:02}.rs"), 1)));
        after.insert(root.join("src/00.rs"), None);
        after.insert(PathBuf::from("/elsewhere/Cargo.toml"), Some(2));
        let changes = FileChanges::between(&before, &after, root);
        assert_eq!(changes.added.len(), 26);
        assert_eq!(
            changes.added[0], "/elsewhere/Cargo.toml",
            "outside the project"
        );
        assert_eq!(changes.modified, ["src/00.rs"], "unreadable now");
        let listed = changes.listed();
        assert_eq!(listed.len(), 20);
        assert!(listed.iter().all(|(kind, _)| *kind == "added"));
        let described = changes.describe();
        assert!(
            described.starts_with(
                "; changed files (26 added, 0 removed, 1 modified): \
                 added /elsewhere/Cargo.toml, added gen/00.rs,"
            ),
            "{described}"
        );
        assert!(described.ends_with(", and 7 more"), "{described}");
        assert_eq!(FileChanges::default().describe(), "");
    }

    #[test]
    fn an_added_lockfile_is_named_as_one_the_run_wrote() {
        let lockfile = FileChanges {
            added: vec!["crates/dep/Cargo.lock".into()],
            ..FileChanges::default()
        };
        let described = lockfile.describe();
        assert!(
            described.ends_with("running again will find it in place"),
            "{described}"
        );
        let source = FileChanges {
            added: vec!["src/Cargo.lock.rs".into()],
            modified: vec!["Cargo.lock".into()],
            ..FileChanges::default()
        };
        assert!(!source.describe().contains("running again"));
    }
}
