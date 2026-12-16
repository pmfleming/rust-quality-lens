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
//! there now. Anything else cleans as before.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::util::{stable_hash, write_json};

/// The stamp's name inside cargo-llvm-cov's target directory.
const STAMP: &str = "rqlens-coverage-build.json";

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
    /// the next run cleans.
    pub(super) fn start(&self) {
        self.write(false);
    }

    /// Records that the run completed and which executables it left.
    pub(super) fn complete(&self) {
        self.write(true);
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
/// `CARGO_LLVM_COV*` environment, and every workspace target. `None` when
/// one of them is unknown.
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
    let environment = std::env::vars()
        .filter(|(name, _)| name.starts_with("LLVM") || name.starts_with("CARGO_LLVM_COV"))
        .collect::<std::collections::BTreeMap<_, _>>();
    snapshot.toolchain.rustc_version.as_ref()?;
    let material = json!({
        "format": 1,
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

/// Every file in the build's profile directories, with its size and
/// modification time, sorted: what the export may read.
fn executables(directory: &Path) -> Vec<(String, u64, u128)> {
    let mut files = Vec::new();
    for profile in ["debug", "release"] {
        for sub in ["", "deps", "examples"] {
            let Ok(entries) = std::fs::read_dir(directory.join(profile).join(sub)) else {
                continue;
            };
            files.extend(
                entries
                    .flatten()
                    .filter_map(|entry| executable(directory, &entry)),
            );
        }
    }
    files.sort();
    files
}

/// A file's path under `directory`, size and modification time in nanoseconds.
fn executable(directory: &Path, entry: &std::fs::DirEntry) -> Option<(String, u64, u128)> {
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
}
