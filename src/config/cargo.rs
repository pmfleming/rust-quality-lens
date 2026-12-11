//! Cargo metadata: source roots, local packages and path-dependency inputs.
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::VerificationConfig;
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
                metadata["packages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|package| package["manifest_path"].as_str())
                    .map(PathBuf::from),
            );
            Some(metadata)
        })
        .collect()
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
        && metadata["packages"]
            .as_array()
            .into_iter()
            .flatten()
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

/// How long loading the configuration waits for `cargo metadata`.
pub(super) const METADATA_TIMEOUT: Duration = Duration::from_secs(30);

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
    crate::command_runner::checked_output(&mut command, METADATA_TIMEOUT)
        .ok()
        .and_then(|output| serde_json::from_str(&output.stdout).ok())
}

pub(super) fn metadata_source_roots(project_root: &Path, metadata: &Value) -> BTreeSet<PathBuf> {
    let project_root = absolutize(project_root);
    metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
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
