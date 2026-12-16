//! Where helpers are built when rqlens runs inside a coverage run.
//!
//! In a `cargo llvm-cov` run, Cargo's compiler wrapper instruments every
//! crate of the measured workspace that is compiled in that environment,
//! including a helper rqlens builds with a nested `cargo build`, and every
//! instrumented program writes its profile into the run's target directory
//! (the directory `LLVM_PROFILE_FILE` names). The report, however, reads
//! only executables under the target directory's `debug` directory, so a
//! helper built in rqlens's cache ran instrumented and was reported as never
//! executed. Cargo also does not rebuild when only the wrapper changes, so an
//! instrumented helper in the cache served later ordinary runs, which wrote
//! `default_*.profraw` files into the measured project.
//!
//! So, inside a coverage run, rqlens builds its helpers in the run's target
//! directory (`rqlens-helpers/<manifest digest>`) instead of its cache, and
//! links every helper it runs into [`crate::util::coverage_helpers`], where
//! the report reads it. `rqlens measure coverage` empties that directory
//! before each run, so its report reads only helpers that ran in it.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Where helpers are built.
#[derive(Debug, PartialEq)]
pub(super) enum Place {
    /// rqlens's cache: not inside a coverage run.
    Cache,
    /// The target directory of the coverage run rqlens runs inside.
    Coverage(PathBuf),
    /// Inside a coverage run whose target directory is unknown: a cache
    /// directory of its own, which ordinary runs never use.
    CoverageCache,
}

impl Place {
    /// The place this process's environment gives.
    pub(super) fn current() -> Self {
        Self::of(|name| std::env::var_os(name))
    }

    /// The place `variable` (the value of an environment variable) gives:
    /// inside a coverage run when `CARGO_LLVM_COV` or cargo-llvm-cov's
    /// compiler wrapper (`__CARGO_LLVM_COV_RUSTC_WRAPPER`) is set, with the
    /// directory of an absolute `LLVM_PROFILE_FILE` as its target directory.
    pub(super) fn of(variable: impl Fn(&str) -> Option<OsString>) -> Self {
        let inside = ["CARGO_LLVM_COV", "__CARGO_LLVM_COV_RUSTC_WRAPPER"]
            .into_iter()
            .any(|name| variable(name).is_some());
        if !inside {
            return Self::Cache;
        }
        let profiles = variable("LLVM_PROFILE_FILE").map(PathBuf::from);
        let target = profiles
            .filter(|path| path.is_absolute())
            .and_then(|path| path.parent().map(Path::to_path_buf));
        target.map_or(Self::CoverageCache, Self::Coverage)
    }

    /// The target directory of helpers built from the manifest `digest`.
    pub(super) fn target_dir(&self, digest: &str) -> PathBuf {
        match self {
            Self::Cache => crate::util::helper_cache_root().join("builds"),
            Self::Coverage(target) => target.join("rqlens-helpers"),
            Self::CoverageCache => crate::util::helper_cache_root().join("coverage-builds"),
        }
        .join(digest)
    }

    /// Links `binary`, built from the manifest `digest`, where the coverage
    /// run's report reads it; nothing outside a coverage run.
    pub(super) fn publish(&self, digest: &str, binary: &Path) -> std::io::Result<()> {
        match self {
            Self::Coverage(target) => {
                link(binary, &crate::util::coverage_helpers(target).join(digest))
            }
            Self::Cache | Self::CoverageCache => Ok(()),
        }
    }
}

/// Places `binary` in `directory` under its own name, a hard link or else a
/// copy with its modification time, replacing another file atomically; does
/// nothing when the file there already is `binary` as it is now.
fn link(binary: &Path, directory: &Path) -> std::io::Result<()> {
    static STAGED: AtomicUsize = AtomicUsize::new(0);
    let name = binary.file_name().unwrap_or_default();
    let published = directory.join(name);
    let identity = super::stamp::identity;
    if identity(binary).is_some() && identity(&published) == identity(binary) {
        return Ok(());
    }
    std::fs::create_dir_all(directory)?;
    let mut staged = OsString::from(".");
    staged.push(name);
    staged.push(format!(
        ".{}-{}",
        std::process::id(),
        STAGED.fetch_add(1, Ordering::Relaxed)
    ));
    let staged = directory.join(staged);
    if std::fs::hard_link(binary, &staged).is_err() {
        std::fs::copy(binary, &staged)?;
        let modified = std::fs::metadata(binary)?.modified()?;
        std::fs::File::options()
            .write(true)
            .open(&staged)?
            .set_modified(modified)?;
    }
    std::fs::rename(&staged, &published)
}

#[cfg(test)]
mod tests {
    use super::Place;
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::path::PathBuf;

    /// The place an environment of `variables` gives.
    fn place(variables: &[(&str, &str)]) -> Place {
        let variables = variables
            .iter()
            .map(|(name, value)| (name.to_string(), OsString::from(value)))
            .collect::<HashMap<_, _>>();
        Place::of(|name| variables.get(name).cloned())
    }

    #[test]
    fn a_coverage_run_builds_helpers_in_its_own_target_directory() {
        let profiles = (
            "LLVM_PROFILE_FILE",
            "/work/target/llvm-cov-target/w-%p-%m.profraw",
        );
        let target = PathBuf::from("/work/target/llvm-cov-target");
        assert_eq!(place(&[]), Place::Cache);
        assert_eq!(place(&[profiles]), Place::Cache, "profiles alone");
        assert_eq!(
            place(&[("CARGO_LLVM_COV", "1"), profiles]),
            Place::Coverage(target.clone())
        );
        assert_eq!(
            place(&[("__CARGO_LLVM_COV_RUSTC_WRAPPER", "1"), profiles]),
            Place::Coverage(target.clone()),
            "the compiler wrapper alone instruments a nested build"
        );
        for profiles in [None, Some("w-%p.profraw")] {
            let mut variables = vec![("CARGO_LLVM_COV", "1")];
            variables.extend(profiles.map(|path| ("LLVM_PROFILE_FILE", path)));
            assert_eq!(place(&variables), Place::CoverageCache, "{profiles:?}");
        }
        let built = Place::Coverage(target.clone()).target_dir("d1");
        assert_eq!(built, target.join("rqlens-helpers/d1"));
        assert!(
            !built.starts_with(target.join("debug")),
            "never read by reports"
        );
        let cache = Place::Cache.target_dir("d1");
        assert_ne!(Place::CoverageCache.target_dir("d1"), cache);
        assert!(!cache.starts_with(&target));
    }

    #[test]
    fn a_helper_is_published_where_the_report_reads_it() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let binary = directory.path().join("build/release/helper");
        std::fs::create_dir_all(binary.parent().unwrap_or(directory.path()))?;
        std::fs::write(&binary, "first")?;
        let target = directory.path().join("cov");
        let published = crate::util::coverage_helpers(&target).join("d1/helper");
        Place::Cache.publish("d1", &binary)?;
        assert!(!published.exists(), "outside a coverage run");
        let place = Place::Coverage(target.clone());
        place.publish("d1", &binary)?;
        assert_eq!(std::fs::read_to_string(&published)?, "first");
        place.publish("d1", &binary)?;
        // A rebuild writes a new file; the published one is replaced.
        std::fs::remove_file(&binary)?;
        std::fs::write(&binary, "second")?;
        place.publish("d1", &binary)?;
        assert_eq!(std::fs::read_to_string(&published)?, "second");
        let names = std::fs::read_dir(published.parent().unwrap_or(&target))?;
        assert_eq!(names.count(), 1, "no staged file is left");
        Ok(())
    }
}
