use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

pub(crate) struct FileLock {
    file: File,
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) fn lock_file(path: &Path) -> Result<FileLock> {
    let mut lock_path = path.to_path_buf();
    lock_path.add_extension("lock");
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening lock file {}", lock_path.display()))?;
    file.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;
    Ok(FileLock { file })
}

pub(crate) fn write_json(path: &Path, payload: &Value) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary = NamedTempFile::new_in(parent)?;
    writeln!(temporary, "{}", serde_json::to_string_pretty(payload)?)?;
    temporary.as_file_mut().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

pub(crate) fn repo_root() -> Result<PathBuf> {
    Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// The helper crate's sources, compiled in for installs without a checkout.
/// `bundled_helper_sources_match_the_helper_crate` keeps them current.
const BUNDLED_HELPERS: [(&str, &str); 15] = [
    (
        "src/bin/ast_hasher.rs",
        include_str!("bundled_helpers/src/bin/ast_hasher.rs.txt"),
    ),
    (
        "src/bin/rust_facts/complexity.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/complexity.rs.txt"),
    ),
    (
        "src/bin/rust_facts/fallback.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/fallback.rs.txt"),
    ),
    (
        "src/bin/rust_facts/items.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/items.rs.txt"),
    ),
    (
        "src/bin/rust_facts/main.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/main.rs.txt"),
    ),
    (
        "src/bin/rust_facts/syntax.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/syntax.rs.txt"),
    ),
    (
        "src/bin/rust_facts/tests.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/tests.rs.txt"),
    ),
    (
        "src/bin/rust_facts/visitor.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/visitor.rs.txt"),
    ),
    (
        "src/bin/rust_facts/walk.rs",
        include_str!("bundled_helpers/src/bin/rust_facts/walk.rs.txt"),
    ),
    (
        "src/documentation.rs",
        include_str!("bundled_helpers/src/documentation.rs.txt"),
    ),
    (
        "src/expansion.rs",
        include_str!("bundled_helpers/src/expansion.rs.txt"),
    ),
    (
        "src/halstead.rs",
        include_str!("bundled_helpers/src/halstead.rs.txt"),
    ),
    (
        "src/lexical.rs",
        include_str!("bundled_helpers/src/lexical.rs.txt"),
    ),
    ("src/lib.rs", include_str!("bundled_helpers/src/lib.rs.txt")),
    (
        "src/safety_comments.rs",
        include_str!("bundled_helpers/src/safety_comments.rs.txt"),
    ),
];

pub(crate) fn bundled_helper_manifest() -> Result<PathBuf> {
    let checkout_manifest = repo_root()?.join("rust_helpers").join("Cargo.toml");
    if checkout_manifest.is_file() {
        return Ok(checkout_manifest);
    }
    let sources = BUNDLED_HELPERS;
    let source_identity = sources
        .iter()
        .map(|(path, source)| format!("{path}\n{source}"))
        .collect::<String>();
    let root = helper_cache_root().join(format!(
        "{}-{}",
        env!("CARGO_PKG_VERSION"),
        stable_hash(&source_identity)
    ));
    let _cache_lock = lock_file(&root)?;
    write_if_changed(
        &root.join("Cargo.toml"),
        r#"[package]
name = "rust-quality-lens-helpers"
version = "0.0.0"
edition = "2024"
rust-version = "1.95"
publish = false

[dependencies]
proc-macro2 = { version = "1.0", features = ["span-locations"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
syn = { version = "2.0", features = ["full", "visit"] }
quote = "1.0"
tree-sitter = "=0.25.3"
tree-sitter-rust = "=0.23.2"
"#,
    )?;
    for (path, source) in sources {
        write_if_changed(&root.join(path), source)?;
    }
    Ok(root.join("Cargo.toml"))
}

/// Names the directory rqlens keeps its caches in (built helpers, semantic
/// identity entries) instead of the user cache directory. Tests set it, so
/// that a test run leaves the owner's caches alone.
pub(crate) const CACHE_DIR_ENV: &str = "RQLENS_CACHE_DIR";

/// rqlens's cache directory: `$RQLENS_CACHE_DIR` when set, else
/// `$XDG_CACHE_HOME/rqlens`, else `~/.cache/rqlens`. Unit tests use
/// `tmp/rqlens-cache` in the Cargo target directory in place of the user cache
/// directory.
pub(crate) fn user_cache_root() -> PathBuf {
    let named = env::var_os(CACHE_DIR_ENV);
    #[cfg(test)]
    let named = named.or_else(|| test_cache_root().map(PathBuf::into_os_string));
    cache_root(named, env::var_os("XDG_CACHE_HOME"), env::var_os("HOME"))
}

/// rqlens's cache directory given the values of `RQLENS_CACHE_DIR`,
/// `XDG_CACHE_HOME` and `HOME`; an empty value counts as unset.
fn cache_root(named: Option<OsString>, xdg: Option<OsString>, home: Option<OsString>) -> PathBuf {
    let set = |value: Option<OsString>| value.filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(directory) = set(named) {
        return absolutize(directory);
    }
    set(xdg)
        .or_else(|| set(home).map(|home| home.join(".cache")))
        .unwrap_or_else(env::temp_dir)
        .join("rqlens")
}

/// The cache directory of unit tests: `tmp/rqlens-cache` in the Cargo
/// target directory that holds the test executable, the directory the
/// integration tests pass as `RQLENS_CACHE_DIR` (`CARGO_TARGET_TMPDIR`), so
/// helpers built by one test serve every later test, in this run and the
/// next.
#[cfg(test)]
fn test_cache_root() -> Option<PathBuf> {
    // The executable is `<target>/<profile>/deps/<name>`.
    let executable = env::current_exe().ok()?;
    let target = executable.parent()?.parent()?.parent()?;
    Some(target.join("tmp").join("rqlens-cache"))
}

pub(crate) fn helper_cache_root() -> PathBuf {
    user_cache_root().join("helpers")
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents).with_context(|| format!("writing bundled helper {}", path.display()))
}

pub(crate) fn resolve_config_path(path: PathBuf, config_dir: &Path) -> PathBuf {
    // Path::join replaces the base for absolute paths, on each native platform.
    absolutize(config_dir.join(path))
}

pub(crate) use resolve_config_path as resolve_project_path;

/// `path` canonicalized when it exists, otherwise as given.
pub(crate) fn canonical_or_original(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A comparable `/`-separated key for `path`, canonical when it exists.
pub(crate) fn canonical_key(path: impl AsRef<Path>) -> String {
    normalize_slashes(canonical_or_original(path.as_ref()))
}

pub(crate) fn absolutize(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

/// Format a project-relative path, retaining absolute paths outside the root.
pub(crate) fn project_relative_path(root: &Path, path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    let absolute = if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(root.join(path))
    };
    normalize_slashes(absolute.strip_prefix(root).unwrap_or(&absolute))
}

pub(crate) fn normalize_slashes(path: impl AsRef<Path>) -> String {
    path.as_ref().to_string_lossy().replace('\\', "/")
}

pub(crate) fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(crate) fn over_free(value: f64, free: f64, weight: f64, cap: f64) -> f64 {
    ((value - free).max(0.0) * weight).min(cap)
}

/// Seed of every FNV-1a hash in rqlens.
pub(crate) const FNV_SEED: u64 = 1469598103934665603;

pub(crate) fn stable_hash(value: &str) -> String {
    format!("{:016x}", fnv1a(FNV_SEED, value.as_bytes()))
}

/// Tells builds of one rqlens version apart by the executable's size and
/// modification time, so a rebuilt executable is another build; `unknown`
/// when the executable cannot be found.
pub(crate) fn build_identity() -> &'static str {
    static IDENTITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IDENTITY.get_or_init(|| {
        env::current_exe()
            .and_then(fs::metadata)
            .map(|metadata| {
                let modified = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|age| age.as_nanos())
                    .unwrap_or_default();
                stable_hash(&format!("{}\0{modified}", metadata.len()))
            })
            .unwrap_or_else(|_| "unknown".into())
    })
}

#[cfg(test)]
pub(crate) fn write_preserving_mtime(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let modified = fs::metadata(path)?.modified()?;
    fs::write(path, bytes)?;
    fs::File::options()
        .write(true)
        .open(path)?
        .set_times(fs::FileTimes::new().set_modified(modified))
}

fn quality_input_inventory(
    project_root: &Path,
    source_roots: &[String],
    extra_inputs: &[String],
    excluded: &[PathBuf],
) -> (BTreeSet<PathBuf>, Vec<String>) {
    let mut files = BTreeSet::new();
    let mut read_errors = Vec::new();
    for (root, explicit) in std::iter::once((project_root, false))
        .chain(source_roots.iter().map(|root| (Path::new(root), false)))
        .chain(extra_inputs.iter().map(|root| (Path::new(root), true)))
    {
        for entry in WalkDir::new(root).into_iter().filter_entry(|entry| {
            !ignored_input_directory(entry.path(), root)
                && (explicit || !excluded.iter().any(|path| entry.path().starts_with(path)))
        }) {
            match entry {
                Ok(entry)
                    if entry.path().is_file() && (explicit || is_quality_input(entry.path())) =>
                {
                    files.insert(absolutize(entry.path()));
                }
                Ok(_) => {}
                Err(error) => read_errors.push(error.to_string()),
            }
        }
    }
    read_errors.sort();
    read_errors.dedup();
    (files, read_errors)
}

/// Each quality input file's own content digest, by absolute path; `None`
/// when it could not be read. Two of these name the files that changed.
pub(crate) type InputFiles = BTreeMap<PathBuf, Option<u64>>;

/// Digest of the quality inputs' project-relative paths and contents. With
/// `files`, also records each file's own content digest there; the digest
/// itself is the same either way.
pub(crate) fn quality_input_fingerprint(
    project_root: &Path,
    source_roots: &[String],
    extra_inputs: &[String],
    excluded: &[PathBuf],
    mut files: Option<&mut InputFiles>,
) -> Value {
    let (inventory, mut read_errors) =
        quality_input_inventory(project_root, source_roots, extra_inputs, excluded);
    let mut hash = 1469598103934665603;
    let mut observed = 0usize;
    for path in inventory {
        let relative = path.strip_prefix(project_root).unwrap_or(&path);
        hash = fnv1a(hash, normalize_slashes(relative).as_bytes());
        hash = fnv1a(hash, &[0]);
        let content = match fs::read(&path) {
            Ok(bytes) => {
                hash = fnv1a(hash, &bytes);
                observed += 1;
                Some(bytes)
            }
            Err(error) => {
                read_errors.push(format!("{}: {error}", path.display()));
                None
            }
        };
        hash = fnv1a(hash, &[0xff]);
        if let Some(files) = files.as_deref_mut() {
            files.insert(path, content.map(|bytes| fnv1a(FNV_SEED, &bytes)));
        }
    }
    json!({
        "algorithm": "fnv1a64-path-and-content-v1",
        "digest": format!("{hash:016x}"),
        "file_count": observed,
        "read_errors": read_errors,
        "complete": read_errors.is_empty(),
    })
}

/// Folds `bytes` into an FNV-1a hash; start from [`FNV_SEED`].
pub(crate) fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    hash
}

fn ignored_input_directory(path: &Path, project_root: &Path) -> bool {
    path != project_root
        && path
            .file_name()
            .is_some_and(|name| matches!(name.to_str(), Some(".git" | ".direnv" | "target")))
}

fn is_quality_input(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
        || matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some(
                "Cargo.toml"
                    | "Cargo.lock"
                    | "rust-toolchain"
                    | "rust-toolchain.toml"
                    | "rqlens.toml"
                    | "deny.toml"
                    | "rustfmt.toml"
                    | ".rustfmt.toml"
                    | "clippy.toml"
                    | ".clippy.toml"
                    | "LICENSE"
                    | "LICENSE.md"
                    | "LICENSE-MIT"
                    | "LICENSE-APACHE"
                    | "CONTRIBUTING.md"
                    | "CODE_OF_CONDUCT.md"
                    | "SECURITY.md"
                    | "CHANGELOG.md"
                    | "CHANGES.md"
            )
        )
        || (path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == ".cargo")
            && matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("config" | "config.toml")
            ))
}

pub(crate) fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

pub(crate) fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

pub(crate) fn iter_rust_files(paths: &[String]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .iter()
        .flat_map(rust_files_at)
        .filter(|path| seen.insert(absolutize(path)))
        .collect()
}

fn rust_files_at(raw_path: &String) -> Vec<PathBuf> {
    let path = PathBuf::from(raw_path);
    if is_rust_file(&path) {
        return vec![path];
    }
    if !path.is_dir() {
        return Vec::new();
    }
    WalkDir::new(path)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || !matches!(
                    entry.file_name().to_str(),
                    Some(".git" | ".direnv" | "target")
                )
        })
        .filter_map(Result::ok)
        .map(|entry| entry.into_path())
        .filter(|path| is_rust_file(path))
        .collect()
}

fn is_rust_file(path: &Path) -> bool {
    path.is_file()
        && path.extension().is_some_and(|extension| extension == "rs")
        && !normalize_slashes(path).contains("/bundled_helpers/")
}

#[cfg(test)]
mod tests {
    use super::{BUNDLED_HELPERS, cache_root, repo_root};
    use std::path::PathBuf;
    use walkdir::WalkDir;

    #[test]
    fn a_named_cache_directory_replaces_the_user_cache() {
        let value = |text: &str| Some(text.into());
        let root = |named, xdg| cache_root(named, xdg, value("/home/u"));
        assert_eq!(
            root(value("/tmp/tests"), value("/xdg")),
            PathBuf::from("/tmp/tests")
        );
        assert_eq!(root(None, value("/xdg")), PathBuf::from("/xdg/rqlens"));
        assert_eq!(
            root(value(""), value("")),
            PathBuf::from("/home/u/.cache/rqlens"),
            "empty values count as unset"
        );
        if std::env::var_os(super::CACHE_DIR_ENV).is_none() {
            assert!(super::user_cache_root().ends_with("tmp/rqlens-cache"));
        }
    }

    /// Every helper source is bundled, as it is in the checkout.
    #[test]
    fn bundled_helper_sources_match_the_helper_crate() -> anyhow::Result<()> {
        let crate_root = repo_root()?.join("rust_helpers");
        let mut sources = WalkDir::new(crate_root.join("src"))
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rs"))
            .filter_map(|entry| {
                let relative = entry.path().strip_prefix(&crate_root).ok()?;
                Some(super::normalize_slashes(relative))
            })
            .collect::<Vec<_>>();
        sources.sort();
        let bundled = BUNDLED_HELPERS.map(|(path, _)| path.to_string());
        assert_eq!(
            sources, bundled,
            "bundle every helper source, in path order"
        );
        for (path, text) in BUNDLED_HELPERS {
            let current = std::fs::read_to_string(crate_root.join(path))?;
            assert!(
                current == text,
                "src/bundled_helpers/{path}.txt is out of date"
            );
        }
        Ok(())
    }
}
