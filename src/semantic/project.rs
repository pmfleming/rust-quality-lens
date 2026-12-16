//! A rust-project.json for sources Cargo cannot load, so rust-analyzer can
//! still resolve their references.
use anyhow::Result;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::absolute_path;
use crate::config::LensConfig;
use crate::facts::FileFacts;
use crate::util::{canonical_key, write_json};

pub(super) fn detached_rust_project(
    config: &LensConfig,
    facts: &[FileFacts],
) -> Result<Option<PathBuf>> {
    if cargo_loads(config) {
        return Ok(None);
    }
    fs::create_dir_all(&config.output_dir)?;
    let path = config.output_dir.join("rust-project.json");
    let roots = facts
        .iter()
        .filter(|fact| fact.target_kind != "module")
        .collect::<Vec<_>>();
    let roots = if roots.is_empty() {
        facts.first().into_iter().collect::<Vec<_>>()
    } else {
        roots
    };
    let target_cfgs = rustc_cfgs(config);
    let crates = roots
        .iter()
        .enumerate()
        .map(|(index, fact)| {
            let mut cfgs = target_cfgs.clone();
            cfgs.extend(feature_cfgs(config, &fact.path));
            // Executables are not library dependencies. Use the declared library
            // target name; Cargo packages can override their default crate name.
            let deps = roots
                .iter().enumerate()
                .filter(|(candidate, root)| *candidate != index && root.target_kind == "lib")
                .map(|(candidate, root)| {
                    json!({"crate": candidate, "name": root.target_name.replace('-', "_")})
                })
                .collect::<Vec<_>>();
            json!({
                "root_module": canonical_key(absolute_path(config, &fact.path)),
                "edition": "2024",
                "display_name": fact.target_name,
                "deps": deps,
                "cfg": cfgs,
                "env": {},
                "is_workspace_member": true,
                "source": {
                    "include_dirs": [canonical_key(&config.project_root)],
                    "exclude_dirs": [canonical_key(config.project_root.join("target"))]
                }
            })
        })
        .collect::<Vec<_>>();
    write_json(&path, &json!({"crates": crates}))?;
    Ok(Some(path))
}

/// Whether `cargo metadata --all-features` succeeds within the identity
/// timeout; the configuration's metadata answers when it was read the same way.
fn cargo_loads(config: &LensConfig) -> bool {
    let timeout = Duration::from_secs(config.identity_timeout_seconds);
    let offline = config.identity_offline;
    if config
        .metadata_as_if_run(offline, &["--all-features"])
        .is_some()
    {
        return true;
    }
    let mut metadata = Command::new("cargo");
    metadata.args(["metadata", "--format-version", "1", "--all-features"]);
    if offline {
        metadata.arg("--offline");
    }
    crate::command_runner::checked_output(metadata.current_dir(&config.project_root), timeout)
        .is_ok()
}

/// The target's cfg set for the detached project, asked within the identity
/// timeout like the resolution it enables.
fn rustc_cfgs(config: &LensConfig) -> Vec<String> {
    crate::command_runner::checked_output(
        Command::new("rustc")
            .args(["--print", "cfg"])
            .current_dir(&config.project_root),
        Duration::from_secs(config.identity_timeout_seconds),
    )
    .ok()
    .map(|output| output.stdout)
    .map(|output| output.lines().map(str::to_string).collect())
    .unwrap_or_default()
}

fn feature_cfgs(config: &LensConfig, source_path: &str) -> Vec<String> {
    let mut directory = absolute_path(config, source_path)
        .parent()
        .map(Path::to_path_buf);
    while let Some(current) = directory {
        let manifest = current.join("Cargo.toml");
        if manifest.is_file() {
            let features = fs::read_to_string(manifest)
                .ok()
                .and_then(|contents| toml::from_str::<toml::Value>(&contents).ok())
                .and_then(|manifest| manifest.get("features").cloned())
                .and_then(|features| features.as_table().cloned())
                .map(|features| {
                    features
                        .keys()
                        .map(|feature| format!("feature=\"{feature}\""))
                        .collect()
                })
                .unwrap_or_default();
            return features;
        }
        if current == config.project_root {
            break;
        }
        directory = current.parent().map(Path::to_path_buf);
    }
    Vec::new()
}
