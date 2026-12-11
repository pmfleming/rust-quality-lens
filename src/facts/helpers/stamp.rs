//! A stamp beside a built helper recording what it was built from, so a
//! process can skip `cargo build` while none of it changed.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::config::LensConfig;
use crate::util::{FNV_SEED, fnv1a, normalize_slashes};

/// Changes whenever what a stamp records changes.
const STAMP_VERSION: u64 = 1;

/// Files of the helper's workspace root that its build reads.
const WORKSPACE_FILES: [&str; 4] = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
];

/// Everything a build of a bundled helper depends on: every file of the
/// helper package, its workspace manifest, lockfile and toolchain files, the
/// compiler and Cargo versions, and the Cargo configuration and environment
/// of the directory it is built from.
#[derive(Debug, PartialEq)]
pub(super) struct BuildInputs(Value);

impl BuildInputs {
    /// The inputs of building `bin` from `manifest`, or `None` when they
    /// cannot all be known: a configured `rust.helper_manifest` may read
    /// files rqlens cannot list, and any file that cannot be read, a missing
    /// version or missing helper metadata is a doubt.
    pub(super) fn of(config: &LensConfig, manifest: &Path, bin: &str) -> Option<Self> {
        let bundled = crate::util::bundled_helper_manifest().ok()?;
        if crate::util::canonical_or_original(&bundled) != manifest {
            return None;
        }
        let workspace = config.helper_metadata.as_ref()?["workspace_root"].as_str()?;
        let workspace = Path::new(workspace);
        let toolchain = crate::toolchain::snapshot(&config.project_root);
        Some(Self(json!({
            "stamp_version": STAMP_VERSION,
            "bin": bin,
            "manifest": normalize_slashes(manifest),
            "package": tree_digest(manifest.parent()?)?,
            "workspace": files_digest(workspace, &WORKSPACE_FILES)?,
            "rustc": toolchain.rustc_version?,
            "host": toolchain.host,
            "llvm": toolchain.llvm_version,
            "cargo": toolchain.cargo_version?,
            "build_context": crate::lint_profiles::cargo_build_context(&config.project_root)?,
        })))
    }

    /// Whether `binary` exists and its stamp says it was built from these
    /// inputs and has not been rebuilt since.
    pub(super) fn built(&self, binary: &Path) -> bool {
        let stamp = fs::read_to_string(stamp_path(binary))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        stamp.is_some_and(|stamp| {
            stamp["inputs"] == self.0 && Some(&stamp["binary"]) == identity(binary).as_ref()
        })
    }

    /// Records that `binary` was just built from these inputs. A stamp that
    /// cannot be written only means the next process builds again.
    pub(super) fn stamp(&self, binary: &Path) {
        let Some(identity) = identity(binary) else {
            return;
        };
        let stamp = json!({"inputs": self.0, "binary": identity});
        let path = stamp_path(binary);
        let written = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))
            .and_then(|mut file| {
                std::io::Write::write_all(&mut file, stamp.to_string().as_bytes())?;
                file.persist(&path).map_err(|error| error.error)
            });
        if let Err(error) = written {
            eprintln!("could not stamp helper {}: {error}", binary.display());
        }
    }
}

fn stamp_path(binary: &Path) -> PathBuf {
    let mut path = binary.as_os_str().to_owned();
    path.push(".rqlens-stamp");
    PathBuf::from(path)
}

/// The built file as it is now: any rebuild, by any process, changes it.
fn identity(binary: &Path) -> Option<Value> {
    let metadata = fs::metadata(binary).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(json!({"len": metadata.len(), "modified_ns": modified.as_nanos().to_string()}))
}

/// A digest of every file under `root` by relative path and content,
/// skipping `target` and `.git` directories.
fn tree_digest(root: &Path) -> Option<String> {
    let mut files = Vec::new();
    let walk = walkdir::WalkDir::new(root).sort_by_file_name();
    let entries = walk.into_iter().filter_entry(|entry| {
        entry.depth() == 0
            || !entry.file_type().is_dir()
            || !matches!(entry.file_name().to_str(), Some("target" | ".git"))
    });
    for entry in entries {
        let entry = entry.ok()?;
        if !entry.file_type().is_dir() {
            files.push(entry.into_path());
        }
    }
    let mut hash = FNV_SEED;
    for path in files {
        let relative = path.strip_prefix(root).ok()?;
        hash = fnv1a(hash, normalize_slashes(relative).as_bytes());
        hash = fnv1a(hash, &[0]);
        hash = fnv1a(hash, &fs::read(&path).ok()?);
        hash = fnv1a(hash, &[0xff]);
    }
    Some(format!("{hash:016x}"))
}

/// A digest of the files `names` in `directory`, telling an absent file
/// from an empty one.
fn files_digest(directory: &Path, names: &[&str]) -> Option<String> {
    let mut hash = FNV_SEED;
    for name in names {
        hash = fnv1a(hash, name.as_bytes());
        match fs::read(directory.join(name)) {
            Ok(bytes) => {
                hash = fnv1a(hash, &[1]);
                hash = fnv1a(hash, &bytes);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                hash = fnv1a(hash, &[0]);
            }
            Err(_) => return None,
        }
    }
    Some(format!("{hash:016x}"))
}

#[cfg(test)]
mod tests {
    use super::BuildInputs;
    use crate::config::LensConfig;
    use anyhow::Context;
    use std::fs;
    use std::path::PathBuf;

    /// A project's configuration and its bundled helper's manifest.
    fn project() -> anyhow::Result<(tempfile::TempDir, LensConfig, PathBuf)> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::write(root.path().join("src/lib.rs"), "pub fn value() {}")?;
        fs::write(
            root.path().join("rqlens.toml"),
            "source_roots = [\"src\"]\n",
        )?;
        let config = LensConfig::load(Some(root.path().join("rqlens.toml")))?;
        let manifest = crate::util::canonical_or_original(&config.helper_manifest);
        Ok((root, config, manifest))
    }

    #[test]
    fn only_a_bundled_helper_has_known_inputs_and_they_include_cargo_configuration()
    -> anyhow::Result<()> {
        let (root, config, manifest) = project()?;
        let inputs = BuildInputs::of(&config, &manifest, "rust_facts");
        assert!(inputs.is_some(), "the bundled helper's inputs are known");
        assert_eq!(BuildInputs::of(&config, &manifest, "rust_facts"), inputs);
        assert_ne!(BuildInputs::of(&config, &manifest, "ast_hasher"), inputs);
        let custom = root.path().join("helpers/Cargo.toml");
        assert!(BuildInputs::of(&config, &custom, "rust_facts").is_none());
        fs::create_dir(root.path().join(".cargo"))?;
        fs::write(root.path().join(".cargo/config.toml"), "[build]\n")?;
        assert_ne!(BuildInputs::of(&config, &manifest, "rust_facts"), inputs);
        Ok(())
    }

    #[test]
    fn a_stamp_holds_for_its_inputs_until_the_binary_is_rebuilt() -> anyhow::Result<()> {
        let (root, config, manifest) = project()?;
        let inputs = BuildInputs::of(&config, &manifest, "rust_facts").context("inputs")?;
        let binary = root.path().join("rust_facts");
        fs::write(&binary, "built")?;
        assert!(!inputs.built(&binary), "never stamped");
        inputs.stamp(&binary);
        assert!(inputs.built(&binary));
        let other = BuildInputs::of(&config, &manifest, "ast_hasher").context("other")?;
        assert!(!other.built(&binary), "stamped for another helper");
        fs::write(&binary, "rebuilt")?;
        assert!(!inputs.built(&binary), "rebuilt since it was stamped");
        Ok(())
    }
}
