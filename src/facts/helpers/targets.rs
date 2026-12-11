//! Cargo targets of the measured project and its dependencies, indexed by
//! source path, manifest directory and package.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::documentation_path;
use crate::config::LensConfig;
use crate::util::{absolutize, canonical_or_original, normalize_slashes, resolve_project_path};

pub(super) struct TargetMetadata {
    pub(super) target_kind: String,
    pub(super) entrypoint_kind: Option<String>,
    pub(super) package_name: String,
    pub(super) target_name: String,
    pub(super) identity_backend: String,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CargoTarget {
    pub(super) src_path: PathBuf,
    pub(super) manifest_dir: PathBuf,
    pub(super) package_name: String,
    pub(super) target_name: String,
    pub(super) kind: String,
    pub(super) identity_backend: String,
}

/// Cargo targets in order, with each source path canonicalised once.
pub(in crate::facts) struct CargoTargets {
    pub(super) targets: Vec<CargoTarget>,
    /// `path_key` of a source path -> the first target with it.
    by_key: HashMap<String, usize>,
    /// `documentation_path` of a source path -> its targets, in order.
    by_documentation_path: HashMap<String, Vec<usize>>,
    /// Manifest directory -> the last target declared there.
    by_manifest_dir: HashMap<PathBuf, usize>,
    /// Package name -> its targets, in order.
    by_package: HashMap<String, Vec<usize>>,
}

impl CargoTargets {
    pub(super) fn new(targets: Vec<CargoTarget>) -> Self {
        let mut index = Self {
            targets: Vec::new(),
            by_key: HashMap::new(),
            by_documentation_path: HashMap::new(),
            by_manifest_dir: HashMap::new(),
            by_package: HashMap::new(),
        };
        for (position, target) in targets.iter().enumerate() {
            let source = target.src_path.to_string_lossy();
            index
                .by_key
                .entry(path_key(&target.src_path))
                .or_insert(position);
            let documented = index
                .by_documentation_path
                .entry(documentation_path(&source));
            documented.or_default().push(position);
            index
                .by_manifest_dir
                .insert(target.manifest_dir.clone(), position);
            let package = index.by_package.entry(target.package_name.clone());
            package.or_default().push(position);
        }
        index.targets = targets;
        index
    }

    fn at<'a>(
        &'a self,
        positions: Option<&'a Vec<usize>>,
    ) -> impl Iterator<Item = &'a CargoTarget> {
        positions
            .into_iter()
            .flatten()
            .map(|&position| &self.targets[position])
    }

    /// The targets whose source path is the file at `documentation_path`.
    pub(super) fn documentation_roots(&self, documentation_path: &str) -> Vec<&CargoTarget> {
        self.at(self.by_documentation_path.get(documentation_path))
            .collect()
    }

    /// The first target whose source path has this `path_key`.
    fn with_key(&self, key: &str) -> Option<&CargoTarget> {
        self.by_key
            .get(key)
            .map(|&position| &self.targets[position])
    }

    /// The last target declared in the manifest directory `owner`.
    fn in_manifest_dir(&self, owner: &Path) -> Option<&CargoTarget> {
        let position = self.by_manifest_dir.get(owner)?;
        Some(&self.targets[*position])
    }

    fn of_package(&self, package_name: &str) -> impl Iterator<Item = &CargoTarget> {
        self.at(self.by_package.get(package_name))
    }
}

pub(super) fn target_metadata(
    config: &LensConfig,
    path: &str,
    cargo_targets: &CargoTargets,
) -> TargetMetadata {
    let absolute_path = canonical_or_original(&resolve_project_path(
        PathBuf::from(path),
        &config.project_root,
    ));
    if let Some(target) = cargo_targets.with_key(&path_key(&absolute_path)) {
        return target_metadata_for_target(target, &target.kind);
    }
    let owner = crate::config::nearest_manifest(&absolute_path)
        .and_then(|manifest| manifest.parent().map(canonical_or_original));
    if let Some(package) = owner.and_then(|owner| cargo_targets.in_manifest_dir(&owner)) {
        let candidate_targets = cargo_targets
            .of_package(&package.package_name)
            .filter(|target| {
                target
                    .src_path
                    .parent()
                    .is_some_and(|parent| absolute_path.starts_with(parent))
            })
            .collect::<Vec<_>>();
        let target_name = if candidate_targets.len() == 1 {
            candidate_targets[0].target_name.clone()
        } else {
            "shared".to_string()
        };
        let mut metadata = target_metadata_for_kind("module");
        metadata.package_name = package.package_name.clone();
        metadata.target_name = target_name;
        metadata.identity_backend = package.identity_backend.clone();
        return metadata;
    }

    let relative = relative_project_path(config, path);
    let parts = relative.split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["src", "lib.rs"] => target_metadata_for_kind("lib"),
        ["src", "main.rs"] | ["src", "bin", ..] => target_metadata_for_kind("bin"),
        ["tests", file] if file.ends_with(".rs") => target_metadata_for_kind("test"),
        ["benches", file] if file.ends_with(".rs") => target_metadata_for_kind("bench"),
        ["examples", file] if file.ends_with(".rs") => target_metadata_for_kind("example"),
        _ => target_metadata_for_kind("module"),
    }
}

fn target_metadata_for_kind(kind: &'static str) -> TargetMetadata {
    let entrypoint_kind = match kind {
        "bin" | "test" | "bench" | "example" => Some(kind.to_string()),
        _ => None,
    };
    TargetMetadata {
        target_kind: kind.to_string(),
        entrypoint_kind,
        package_name: "unknown".to_string(),
        target_name: "shared".to_string(),
        identity_backend: "path_fallback".to_string(),
    }
}

fn target_metadata_for_target(target: &CargoTarget, kind: &str) -> TargetMetadata {
    let entrypoint_kind =
        matches!(kind, "bin" | "test" | "bench" | "example").then(|| kind.to_string());
    TargetMetadata {
        target_kind: kind.to_string(),
        entrypoint_kind,
        package_name: target.package_name.clone(),
        target_name: target.target_name.clone(),
        identity_backend: target.identity_backend.clone(),
    }
}

pub(in crate::facts) fn cargo_targets(config: &LensConfig) -> CargoTargets {
    if config.cargo_metadata.is_none() && config.source_metadata.is_empty() {
        return CargoTargets::new(manifest_targets(config));
    }
    let mut targets = config
        .cargo_metadata
        .iter()
        .chain(&config.source_metadata)
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .flat_map(|package| {
            let package_name = package["name"].as_str().unwrap_or("unknown").to_string();
            let manifest_dir = package["manifest_path"]
                .as_str()
                .and_then(|path| Path::new(path).parent())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| config.project_root.clone());
            package["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |target| {
                    Some(CargoTarget {
                        src_path: PathBuf::from(target["src_path"].as_str()?),
                        manifest_dir: manifest_dir.clone(),
                        package_name: package_name.clone(),
                        target_name: target["name"].as_str()?.to_string(),
                        kind: cargo_target_kind(&target["kind"]),
                        identity_backend: "cargo_metadata".to_string(),
                    })
                })
        })
        .collect::<Vec<_>>();
    targets.sort();
    targets.dedup();
    CargoTargets::new(targets)
}

fn manifest_targets(config: &LensConfig) -> Vec<CargoTarget> {
    let manifest_path = config.project_root.join("Cargo.toml");
    let Ok(contents) = std::fs::read_to_string(&manifest_path) else {
        return Vec::new();
    };
    let Ok(manifest) = toml::from_str::<toml::Value>(&contents) else {
        return Vec::new();
    };
    let package_name = manifest["package"]["name"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let mut targets = Vec::new();
    for (kind, default_path) in [("lib", "src/lib.rs"), ("bin", "src/main.rs")] {
        let path = config.project_root.join(default_path);
        if path.is_file() {
            targets.push(CargoTarget {
                src_path: path,
                manifest_dir: config.project_root.clone(),
                package_name: package_name.clone(),
                target_name: package_name.clone(),
                kind: kind.to_string(),
                identity_backend: "cargo_manifest".to_string(),
            });
        }
    }
    for kind in ["bin", "test", "bench", "example"] {
        for target in manifest
            .get(kind)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(path) = target.get("path").and_then(toml::Value::as_str) else {
                continue;
            };
            targets.push(CargoTarget {
                src_path: config.project_root.join(path),
                manifest_dir: config.project_root.clone(),
                package_name: package_name.clone(),
                target_name: target
                    .get("name")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(kind)
                    .to_string(),
                kind: kind.to_string(),
                identity_backend: "cargo_manifest".to_string(),
            });
        }
    }
    targets
}

fn cargo_target_kind(kinds: &Value) -> String {
    for candidate in ["lib", "bin", "test", "bench", "example"] {
        if kinds
            .as_array()
            .into_iter()
            .flatten()
            .any(|kind| kind == candidate)
        {
            return candidate.to_string();
        }
    }
    if kinds.as_array().into_iter().flatten().any(|kind| {
        matches!(
            kind.as_str(),
            Some("proc-macro" | "rlib" | "cdylib" | "dylib" | "staticlib")
        )
    }) {
        return "lib".to_string();
    }
    "module".to_string()
}

fn relative_project_path(config: &LensConfig, path: &str) -> String {
    let path = resolve_project_path(PathBuf::from(path), &config.project_root);
    path.strip_prefix(&config.project_root)
        .map(normalize_slashes)
        .unwrap_or_else(|_| normalize_slashes(path))
}

fn path_key(path: impl AsRef<Path>) -> String {
    normalize_slashes(canonical_or_original(&absolutize(path))).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{CargoTarget, CargoTargets, documentation_path, target_metadata};
    use crate::config::LensConfig;

    /// A project with `src/lib.rs` and `src/inner.rs`, and its indexed targets.
    fn indexed() -> anyhow::Result<(tempfile::TempDir, LensConfig, CargoTargets)> {
        let (root, config) = crate::test_support::source_project(Some(""))?;
        let base = crate::util::canonical_or_original(root.path());
        std::fs::write(base.join("Cargo.toml"), "")?;
        std::fs::write(base.join("src/inner.rs"), "")?;
        let target = |src: &str, package: &str, name: &str, kind: &str| CargoTarget {
            src_path: base.join(src),
            manifest_dir: base.clone(),
            package_name: package.into(),
            target_name: name.into(),
            kind: kind.into(),
            identity_backend: "cargo_metadata".into(),
        };
        let targets = CargoTargets::new(vec![
            target("src/../src/lib.rs", "first", "lib", "lib"),
            target("src/lib.rs", "second", "suite", "test"),
            target("bin/MISSING.rs", "second", "gone", "bin"),
        ]);
        Ok((root, config, targets))
    }

    fn path(root: &tempfile::TempDir, relative: &str) -> String {
        let base = crate::util::canonical_or_original(root.path());
        base.join(relative).to_string_lossy().into_owned()
    }

    fn names(targets: Vec<&CargoTarget>) -> Vec<String> {
        let names = targets.iter().map(|target| target.target_name.clone());
        names.collect()
    }

    #[test]
    fn source_paths_match_in_both_forms_with_their_fallbacks() -> anyhow::Result<()> {
        let (root, config, targets) = indexed()?;
        // The canonical source path matches; the first target with it wins.
        let lib = target_metadata(&config, &path(&root, "src/lib.rs"), &targets);
        assert_eq!(lib.package_name, "first");
        let lib = documentation_path(&path(&root, "src/lib.rs"));
        assert_eq!(names(targets.documentation_roots(&lib)), ["lib", "suite"]);
        // A path that cannot be canonicalised keeps its own form: the Cargo
        // path key ignores case, the documentation path does not.
        let missing = path(&root, "bin/missing.rs");
        assert_eq!(
            target_metadata(&config, &missing, &targets).target_name,
            "gone"
        );
        let missing = documentation_path(&missing);
        assert!(names(targets.documentation_roots(&missing)).is_empty());
        Ok(())
    }

    /// A module file belongs to the last target of its manifest directory,
    /// and to the one target of that package whose directory contains it.
    #[test]
    fn module_files_take_the_last_package_of_their_manifest() -> anyhow::Result<()> {
        let (root, config, targets) = indexed()?;
        let inner = target_metadata(&config, &path(&root, "src/inner.rs"), &targets);
        assert_eq!(inner.package_name, "second");
        assert_eq!(inner.target_name, "suite");
        Ok(())
    }
}
