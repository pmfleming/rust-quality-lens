//! Cargo metadata: source roots, local packages and path-dependency inputs.
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::VerificationConfig;
use crate::measurement::field::each;
use crate::util::{absolutize, resolve_project_path};

/// Nearest manifest is an ownership boundary, even if its Cargo metadata fails.
pub(crate) fn nearest_manifest(source: &Path) -> Option<PathBuf> {
    source
        .ancestors()
        .skip(1)
        .map(|parent| parent.join("Cargo.toml"))
        .find(|manifest| manifest.is_file())
}

pub(super) fn source_project_metadata(
    roots: &[String],
    primary: Option<&Value>,
    offline: bool,
    locked: bool,
) -> Vec<Value> {
    let mut known = primary
        .into_iter()
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .filter_map(|package| package["manifest_path"].as_str())
        .map(PathBuf::from)
        .collect::<BTreeSet<_>>();
    let manifests = crate::util::iter_rust_files(roots)
        .iter()
        .filter_map(|path| nearest_manifest(path))
        .collect::<BTreeSet<_>>();
    // Independent projects do not inherit the primary workspace's feature names.
    let verification = VerificationConfig {
        locked,
        ..Default::default()
    };
    manifests
        .into_iter()
        .filter_map(|manifest| {
            if !known.insert(manifest.clone()) {
                return None;
            }
            let root = manifest.parent()?;
            let metadata = cargo_metadata(root, offline, false, &verification)
                .or_else(|| cargo_metadata(root, offline, true, &verification))?;
            known.extend(
                each(&metadata["packages"])
                    .filter_map(|package| package["manifest_path"].as_str())
                    .map(PathBuf::from),
            );
            Some(metadata)
        })
        .collect()
}

/// Writes the `Cargo.lock` that the run would otherwise have Cargo write
/// mid-measurement, before the input snapshot: one for each local path
/// package inside `project_root` that is no member of a workspace
/// `metadata` describes and has no lockfile beside its manifest. Such a
/// package is linked to rust-analyzer as a Cargo project of its own (see
/// `semantic::lsp::cargo_projects`), and the `cargo metadata` it runs there
/// writes the lockfile, an input, so the run failed as changed. This runs
/// the same command (resolving, offline when `offline`, never `--locked`),
/// which creates a missing lockfile and leaves an existing one as it is. A
/// package Cargo cannot resolve keeps no lockfile.
pub(super) fn prepare_path_package_lockfiles<'a>(
    project_root: &Path,
    metadata: impl Iterator<Item = &'a Value> + Clone,
    offline: bool,
) {
    let members = metadata
        .clone()
        .flat_map(|metadata| each(&metadata["workspace_members"]))
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    let unlocked = metadata
        .flat_map(|metadata| each(&metadata["packages"]))
        .filter(|package| package["source"].is_null())
        .filter(|package| {
            package["id"]
                .as_str()
                .is_some_and(|id| !members.contains(id))
        })
        .filter_map(|package| package["manifest_path"].as_str().map(PathBuf::from))
        .filter(|manifest| manifest.starts_with(project_root))
        .filter(|manifest| !manifest.with_file_name("Cargo.lock").exists())
        .collect::<BTreeSet<_>>();
    for manifest in unlocked {
        let mut command = Command::new("cargo");
        command
            .args(["metadata", "--format-version", "1", "--manifest-path"])
            .arg(&manifest)
            .current_dir(manifest.parent().unwrap_or(project_root));
        if offline {
            command.arg("--offline");
        }
        // Best effort: what Cargo cannot resolve now it cannot write later.
        let _ = crate::command_runner::checked_output(
            &mut command,
            crate::command_runner::DEFAULT_TIMEOUT,
        );
    }
}

pub(super) fn local_package_roots<'a>(
    metadata: impl Iterator<Item = &'a Value>,
) -> BTreeSet<String> {
    metadata
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .filter(|package| package["source"].is_null())
        .filter_map(|package| Path::new(package["manifest_path"].as_str()?).parent())
        .map(|root| root.to_string_lossy().into_owned())
        .collect()
}

pub(crate) fn helper_metadata(manifest: &Path, offline: bool) -> Option<Value> {
    let root = manifest.parent()?;
    cargo_metadata(root, offline, false, &VerificationConfig::default())
        .or_else(|| cargo_metadata(root, offline, true, &VerificationConfig::default()))
}

pub(super) fn unresolved_paths(metadata: &Value) -> bool {
    metadata["resolve"].is_null()
        && each(&metadata["packages"])
            .flat_map(|package| package["dependencies"].as_array().into_iter().flatten())
            .any(|dependency| dependency["path"].is_string())
}

pub(super) fn resolve_fingerprint_input(path: String, project_root: &Path) -> Result<String> {
    anyhow::ensure!(
        !path.trim().is_empty(),
        "fingerprint_inputs must not contain empty paths"
    );
    Ok(resolve_project_path(PathBuf::from(path), project_root)
        .to_string_lossy()
        .into_owned())
}

pub(super) fn local_workspace_inputs(roots: &BTreeSet<String>) -> BTreeSet<String> {
    roots
        .iter()
        .filter_map(|root| {
            Path::new(root).ancestors().find(|directory| {
                fs::read_to_string(directory.join("Cargo.toml"))
                    .ok()
                    .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
                    .is_some_and(|value| value.get("workspace").is_some())
            })
        })
        .flat_map(|directory| {
            [
                "Cargo.toml",
                "Cargo.lock",
                "rust-toolchain",
                "rust-toolchain.toml",
                ".cargo/config",
                ".cargo/config.toml",
            ]
            .into_iter()
            .map(move |name| directory.join(name))
        })
        .filter(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

pub(super) fn discover_rust_source_roots(
    project_root: &Path,
    metadata: Option<&Value>,
) -> Vec<String> {
    let roots = metadata
        .map(|metadata| metadata_source_roots(project_root, metadata))
        .unwrap_or_default();
    if roots.is_empty() {
        vec![project_root.join("src").to_string_lossy().to_string()]
    } else {
        roots
            .into_iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect()
    }
}

/// `cargo metadata` for `project_root`, within the default command bound: it
/// decides the source roots, so a late answer must still be the answer.
pub(crate) fn cargo_metadata(
    project_root: &Path,
    offline: bool,
    no_dependencies: bool,
    verification: &VerificationConfig,
) -> Option<Value> {
    let mut command = Command::new("cargo");
    command
        .args(["metadata", "--format-version", "1"])
        .current_dir(project_root);
    if offline {
        command.arg("--offline");
    }
    if no_dependencies {
        command.arg("--no-deps");
    }
    if verification.locked {
        command.arg("--locked");
    }
    command.args(verification.cargo_feature_arguments());
    crate::command_runner::checked_output(&mut command, crate::command_runner::DEFAULT_TIMEOUT)
        .ok()
        .and_then(|output| serde_json::from_str(&output.stdout).ok())
}

pub(super) fn metadata_source_roots(project_root: &Path, metadata: &Value) -> BTreeSet<PathBuf> {
    let project_root = absolutize(project_root);
    each(&metadata["packages"])
        .filter_map(|package| {
            let manifest = PathBuf::from(package["manifest_path"].as_str()?);
            let package_root = manifest.parent()?.to_path_buf();
            absolutize(&package_root)
                .starts_with(&project_root)
                .then_some((package, package_root))
        })
        .flat_map(|(package, package_root)| {
            let conventional = package_root.join("src");
            let mut roots = BTreeSet::new();
            if conventional.is_dir() {
                roots.insert(conventional);
            }
            for target in package["targets"].as_array().into_iter().flatten() {
                let Some(source) = target["src_path"].as_str().map(PathBuf::from) else {
                    continue;
                };
                if !source.starts_with(package_root.join("src"))
                    && let Some(parent) = source.parent()
                {
                    // A target root such as tools/cli.rs can declare modules below
                    // tools/cli/. Scan from its containing directory so those files
                    // are measured and their module keys remain target-relative.
                    roots.insert(parent.to_path_buf());
                }
            }
            roots
        })
        .collect()
}
