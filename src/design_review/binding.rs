use super::model::{Binding, Config, File, Requirement};
use crate::util::stable_hash;
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
// Versioned freshness protocol: existing RQLens FNV-1a variant, seed
// 1469598103934665603 and multiplier 1099511628211. Not the public helper's
// standard-offset FNV hash and never a cryptographic integrity/authentication claim.
pub(super) const ALGORITHM: &str = "fnv1a64-design-source-v1";
const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Bounded local reads, not a sandbox against concurrently malicious filesystem replacement.
pub(super) fn local_path(root: &Path, relative: &str) -> Result<PathBuf> {
    ensure!(
        !relative.is_empty() && !relative.contains(['\\', '*', '?']),
        "unsupported source/manifest path"
    );
    ensure!(
        Path::new(relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_))),
        "path must be a nonempty project-relative file/directory, without dot/parent/absolute components"
    );
    let mut path = fs::canonicalize(root)?;
    for component in Path::new(relative).components() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => ensure!(
                !metadata.file_type().is_symlink(),
                "symlink scope unsupported: {}",
                path.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}
pub(super) fn snapshot(root: &Path, config: &Config, requirement: &Requirement) -> Result<Binding> {
    ensure!(!requirement.sources.is_empty(), "empty review source scope");
    let root = fs::canonicalize(root)?;
    let manifest = local_path(&root, &config.manifest)?;
    let mut files = BTreeMap::new();
    let mut bytes = 0;
    for source in &requirement.sources {
        let path = local_path(&root, source)?;
        ensure!(path.exists(), "missing review source {}", source);
        capture_scope(&root, &manifest, &path, &mut files, &mut bytes)?;
    }
    ensure!(
        !files.is_empty(),
        "review scope has no regular source files"
    );
    let files = files.into_values().collect::<Vec<_>>();
    let digest = stable_hash(&serde_json::to_string(&files)?);
    Ok(Binding {
        algorithm: ALGORITHM.into(),
        digest,
        files,
    })
}
fn capture_scope(
    root: &Path,
    manifest: &Path,
    path: &Path,
    files: &mut BTreeMap<String, File>,
    bytes: &mut u64,
) -> Result<()> {
    if !path.is_dir() {
        return capture_file(root, manifest, path, files, bytes);
    }
    for entry in walkdir::WalkDir::new(path).follow_links(false) {
        let entry = entry?;
        ensure!(!entry.file_type().is_symlink(), "symlink in review scope");
        if entry.file_type().is_file() {
            capture_file(root, manifest, entry.path(), files, bytes)?;
        } else {
            ensure!(entry.file_type().is_dir(), "non-regular review source");
        }
    }
    Ok(())
}
fn capture_file(
    root: &Path,
    manifest: &Path,
    path: &Path,
    files: &mut BTreeMap<String, File>,
    bytes: &mut u64,
) -> Result<()> {
    let canonical = fs::canonicalize(path)?;
    ensure!(
        canonical.starts_with(root),
        "review source escapes project root"
    );
    ensure!(
        canonical != manifest,
        "review manifest cannot be part of its own source binding"
    );
    let relative = canonical
        .strip_prefix(root)?
        .to_str()
        .context("non-UTF8 review path")?
        .replace('\\', "/");
    if files.contains_key(&relative) {
        return Ok(());
    }
    let metadata = fs::metadata(&canonical)?;
    ensure!(metadata.is_file(), "non-regular review source");
    *bytes = bytes
        .checked_add(metadata.len())
        .context("source byte count overflow")?;
    ensure!(
        files.len() < MAX_FILES && *bytes <= MAX_BYTES,
        "review scope exceeds 512 files / 8 MiB bound"
    );
    let content = String::from_utf8(read_bounded(&canonical, metadata.len())?)
        .context("review sources must be readable UTF-8 text")?;
    ensure!(
        content.len() as u64 == metadata.len()
            && !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "review source changed during capture"
    );
    files.insert(
        relative.clone(),
        File {
            path: relative,
            digest: stable_hash(&content),
            bytes: metadata.len(),
        },
    );
    Ok(())
}
pub(super) fn manifest_bytes(root: &Path, config: &Config) -> Result<Vec<u8>> {
    let path = local_path(root, &config.manifest)?;
    read_bounded(&path, 2 * 1024 * 1024)
}
fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "review input must be a regular file");
    ensure!(metadata.len() <= maximum, "review input exceeds byte bound");
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(maximum.checked_add(1).context("byte limit overflow")?)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= maximum,
        "review input grew beyond byte bound"
    );
    Ok(bytes)
}
