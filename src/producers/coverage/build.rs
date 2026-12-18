//! Whether coverage may keep the instrumented build of its previous run.
//!
//! `cargo llvm-cov` removes the workspace's instrumented artifacts before
//! each run. Keeping them (`cargo llvm-cov clean --profraw-only`, then
//! `--no-clean`) lets Cargo rebuild only what changed. The profiles of
//! earlier runs are always removed. What the kept build cannot be trusted
//! for is a test executable of a target that no longer exists, or one built
//! for other settings, which the export would still read: so the build is
//! kept only when a stamp beside it records the same manifests, lockfile,
//! toolchain, coverage tool, arguments, build environment and target set,
//! says the run that wrote it completed, and lists the executables that are
//! there now. Anything else cleans as before. Helpers rqlens linked for an
//! earlier run's report are removed before every run (see
//! [`crate::util::coverage_helpers`]).
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::util::{stable_hash, write_json};

/// The stamp's name inside cargo-llvm-cov's target directory.
const STAMP: &str = "rqlens-coverage-build.json";

/// Cargo's switch back from its new build-directory layout
/// (`build/<package>/<hash>/out/`, no `deps/`), which Cargo 1.100 always
/// uses, to the layout with `deps/`. It takes the value `1`.
const LAYOUT_OPT_OUT: &str = "__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT";

/// The environment coverage adds to its `cargo llvm-cov` commands: the
/// layout opt-out, unless the environment sets it already.
///
/// cargo-llvm-cov 0.8.5 looks for test executables in `deps/`; under the new
/// layout it reports from the uplifted binaries alone. The opt-out is set
/// whatever the versions: Cargo without the new layout ignores it, and a
/// cargo-llvm-cov that reads the new layout reads the old one too, as it
/// must for older Cargo. Where Cargo no longer honours it,
/// [`super::test_code`] still finds a report that missed the tests.
pub(super) fn environment() -> std::collections::BTreeMap<String, String> {
    let mut environment = std::collections::BTreeMap::new();
    if std::env::var_os(LAYOUT_OPT_OUT).is_none() {
        environment.insert(LAYOUT_OPT_OUT.to_string(), "1".to_string());
    }
    environment
}

/// The layout opt-out's value the coverage commands see, recorded in the
/// evidence: the inherited one, or the `1` [`environment`] adds.
pub(super) fn opt_out_value() -> String {
    std::env::var(LAYOUT_OPT_OUT).unwrap_or_else(|_| "1".to_string())
}

/// The instrumented build of one project, and the key of what it is built
/// for.
pub(super) struct Build {
    /// cargo-llvm-cov's target directory.
    directory: PathBuf,
    /// `None` when a part of the key is unknown: the build is then always
    /// cleaned.
    key: Option<String>,
}

impl Build {
    /// The build `arguments` (the coverage command without its output path)
    /// make for `context`'s inputs, with the coverage tool `version`.
    pub(super) fn new(
        config: &LensConfig,
        context: &RunContext,
        arguments: &[String],
        version: &str,
    ) -> Self {
        let directory = std::env::var_os("CARGO_LLVM_COV_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| config.target_directory().join("llvm-cov-target"));
        Self {
            key: key(config, context, arguments, version),
            directory,
        }
    }

    /// Whether the build left by the previous run may be kept: same key,
    /// that run completed, and its executables are the ones there now.
    pub(super) fn keep(&self) -> bool {
        let Some(key) = &self.key else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(self.directory.join(STAMP)) else {
            return false;
        };
        let stamp: Value = serde_json::from_str(&text).unwrap_or_default();
        stamp["key"] == json!(key)
            && stamp["complete"] == true
            && stamp["executables"] == json!(executables(&self.directory))
    }

    /// Records that a run for this key starts: until [`Self::complete`],
    /// the next run cleans. Removes the helpers rqlens linked for earlier
    /// runs' reports, so this run's report reads only those that run in it.
    pub(super) fn start(&self) {
        let helpers = crate::util::coverage_helpers(&self.directory);
        if let Err(error) = std::fs::remove_dir_all(&helpers)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("could not remove {}: {error}", helpers.display());
        }
        self.write(false);
    }

    /// Records that the run completed and which executables it left.
    pub(super) fn complete(&self) {
        self.write(true);
    }

    /// The layout the build directory has after a run: `deps` when its
    /// `debug` profile has the `deps/` directory cargo-llvm-cov searches,
    /// otherwise `build-dir` (Cargo's new layout).
    pub(super) fn layout(&self) -> &'static str {
        if self.directory.join("debug/deps").is_dir() {
            "deps"
        } else {
            "build-dir"
        }
    }

    fn write(&self, complete: bool) {
        let stamp = json!({"key": self.key, "complete": complete,
            "executables": executables(&self.directory)});
        // Best effort: a stamp that cannot be written means a clean next time.
        let path = self.directory.join(STAMP);
        if write_json(&path, &stamp).is_err() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The digest of what decides the instrumented build: every manifest and
/// lockfile the input snapshot read, the toolchain, the coverage tool, the
/// arguments, the fingerprint's configuration digest (lens settings, Cargo's
/// build environment and configuration files), the `LLVM*` and
/// `CARGO_LLVM_COV*` environment, the build-directory layout opt-out
/// (inherited or added, [`environment`]), and every workspace target.
/// `None` when one of them is unknown.
fn key(
    config: &LensConfig,
    context: &RunContext,
    arguments: &[String],
    version: &str,
) -> Option<String> {
    let snapshot = &context.snapshot;
    let mut manifests = Vec::new();
    for (path, digest) in snapshot.files() {
        let name = path.file_name().and_then(|name| name.to_str());
        if matches!(name, Some("Cargo.toml" | "Cargo.lock")) {
            manifests.push((path.clone(), (*digest)?));
        }
    }
    let targets = config
        .workspace_packages()?
        .into_iter()
        .map(|package| {
            json!([
                package["name"],
                package["manifest_path"],
                package["features"],
                package["targets"]
            ])
        })
        .collect::<Vec<_>>();
    let mut environment = std::env::vars()
        .filter(|(name, _)| {
            name.starts_with("LLVM") || name.starts_with("CARGO_LLVM_COV") || name == LAYOUT_OPT_OUT
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    environment.extend(self::environment());
    snapshot.toolchain.rustc_version.as_ref()?;
    let material = json!({
        "format": 2,
        "manifests": manifests,
        "toolchain": snapshot.toolchain,
        "coverage_tool": version,
        "arguments": arguments,
        "configuration": snapshot.fingerprint["config_digest"].as_str()?,
        "environment": environment,
        "targets": targets,
    });
    Some(stable_hash(&material.to_string()))
}

/// Every file in the build's profile directories and their subdirectories,
/// except `build`, `incremental` and `.fingerprint`, which cargo-llvm-cov
/// does not search either, with its size and modification time, sorted:
/// what the export may read, helpers rqlens linked there included.
fn executables(directory: &Path) -> Vec<(String, u64, u128)> {
    let mut files = Vec::new();
    for profile in ["debug", "release"] {
        let walk = walkdir::WalkDir::new(directory.join(profile)).into_iter();
        let searched = walk.filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || !matches!(
                    entry.file_name().to_str(),
                    Some("build" | "incremental" | ".fingerprint")
                )
        });
        files.extend(
            searched
                .flatten()
                .filter_map(|entry| executable(directory, &entry)),
        );
    }
    files.sort();
    files
}

/// A file's path under `directory`, size and modification time in nanoseconds.
fn executable(directory: &Path, entry: &walkdir::DirEntry) -> Option<(String, u64, u128)> {
    let metadata = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos());
    let name = entry.path().strip_prefix(directory).map_or_else(
        |_| entry.path().display().to_string(),
        |path| path.display().to_string(),
    );
    Some((name, metadata.len(), modified))
}

#[cfg(test)]
mod tests {
    use super::Build;

    #[test]
    fn a_build_is_kept_only_after_a_complete_run_for_the_same_key() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let build = |key: Option<&str>| Build {
            directory: directory.path().to_path_buf(),
            key: key.map(str::to_string),
        };
        let current = build(Some("key"));
        assert!(!current.keep(), "no stamp");
        current.start();
        assert!(!current.keep(), "the run did not complete");
        current.complete();
        assert!(current.keep());
        assert!(!build(Some("other")).keep(), "built for other inputs");
        assert!(!build(None).keep(), "inputs unknown");
        let deps = directory.path().join("debug/deps");
        std::fs::create_dir_all(&deps)?;
        std::fs::write(deps.join("stale-0123"), "")?;
        assert!(!current.keep(), "another executable appeared");
        Ok(())
    }

    #[test]
    fn coverage_asks_cargo_for_the_layout_cargo_llvm_cov_reads() -> anyhow::Result<()> {
        let inherited = std::env::var(super::LAYOUT_OPT_OUT).ok();
        let added = super::environment().remove(super::LAYOUT_OPT_OUT);
        assert_eq!(
            added.is_some(),
            inherited.is_none(),
            "an inherited value is kept"
        );
        assert!(added.is_none_or(|value| value == "1"), "only `1` opts out");
        let directory = tempfile::tempdir()?;
        let build = Build {
            directory: directory.path().to_path_buf(),
            key: None,
        };
        std::fs::create_dir_all(directory.path().join("debug/build/demo/0123/out"))?;
        assert_eq!(build.layout(), "build-dir");
        std::fs::create_dir_all(directory.path().join("debug/deps"))?;
        assert_eq!(build.layout(), "deps");
        Ok(())
    }

    #[test]
    fn linked_helpers_count_as_executables_and_each_run_starts_without_them() -> anyhow::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let build = Build {
            directory: directory.path().to_path_buf(),
            key: Some("key".to_string()),
        };
        build.complete();
        let helpers = crate::util::coverage_helpers(directory.path()).join("d1");
        std::fs::create_dir_all(&helpers)?;
        std::fs::write(helpers.join("rust_facts"), "")?;
        assert!(!build.keep(), "the report would read the linked helper");
        build.complete();
        let ignored = directory.path().join("debug/incremental/rust_facts-0123");
        std::fs::create_dir_all(&ignored)?;
        std::fs::write(ignored.join("s-0.o"), "")?;
        assert!(build.keep(), "a directory the report does not search");
        build.start();
        assert!(!helpers.exists(), "helpers of earlier runs are removed");
        Ok(())
    }
}
