//! One embedded, versioned registry of opt-in lint/guide recommendations.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const REGISTRY: &str = include_str!("../contracts/lint-profiles.json");

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registry {
    pub(crate) schema_version: u32,
    pub(crate) registry_id: String,
    pub(crate) version: u32,
    pub(crate) tested_backend: Value,
    pub(crate) semantics: Value,
    pub(crate) lints: BTreeMap<String, Lint>,
    pub(crate) profiles: Vec<Profile>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lint {
    pub(crate) backend: String,
    pub(crate) default_level_tested: String,
    pub(crate) selected_level: String,
    pub(crate) tool_url: String,
    pub(crate) applicability: String,
    pub(crate) guides: Vec<Guide>,
    pub(crate) limitations: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guide {
    guide: String,
    id: String,
    url: String,
    coverage: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) description: String,
    pub(crate) target_selection: String,
    pub(crate) lints: Vec<String>,
    pub(crate) exceptions: Vec<String>,
}

pub(crate) fn registry() -> Result<Registry> {
    let registry: Registry =
        serde_json::from_str(REGISTRY).context("embedded lint profile registry")?;
    registry.validate()?;
    Ok(registry)
}

impl Registry {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.version == 1,
            "unsupported lint registry version"
        );
        let mut ids = BTreeSet::new();
        for profile in &self.profiles {
            ensure!(
                ids.insert(&profile.id),
                "duplicate lint profile {}",
                profile.id
            );
            self.validate_profile(profile)?;
        }
        for (name, lint) in &self.lints {
            validate_lint_name(name)?;
            ensure!(
                lint.selected_level == "warn",
                "profiles must preserve warning denial"
            );
            ensure!(
                ["allow", "warn", "deny", "forbid"].contains(&lint.default_level_tested.as_str()),
                "invalid default lint level"
            );
            ensure!(
                !lint.guides.is_empty() && lint.tool_url.starts_with("https://"),
                "missing lint provenance: {name}"
            );
        }
        Ok(())
    }

    fn validate_profile(&self, profile: &Profile) -> Result<()> {
        ensure!(
            profile.version == 1 && profile.id.ends_with("-v1"),
            "unversioned lint profile"
        );
        ensure!(
            ["configured", "libraries"].contains(&profile.target_selection.as_str()),
            "unknown profile target selection"
        );
        ensure!(!profile.lints.is_empty(), "empty lint profile");
        let mut lints = BTreeSet::new();
        for name in &profile.lints {
            ensure!(lints.insert(name), "duplicate selected lint {name}");
            ensure!(
                self.lints.contains_key(name),
                "unregistered selected lint {name}"
            );
        }
        Ok(())
    }

    pub(crate) fn select(&self, id: &str) -> Result<&Profile> {
        self.profiles
            .iter()
            .find(|profile| profile.id == id)
            .with_context(|| {
                format!("unknown verification.lint_profile {id:?}; inspect rqlens lint-profiles")
            })
    }

    pub(crate) fn identity(&self, profile: &Profile) -> Value {
        json!({"id": profile.id, "version": profile.version, "registry_id": self.registry_id,
            "registry_version": self.version, "registry_digest": crate::util::stable_hash(REGISTRY)})
    }
}

fn validate_lint_name(name: &str) -> Result<()> {
    let leaf = name.strip_prefix("clippy::").unwrap_or(name);
    ensure!(
        !leaf.is_empty()
            && leaf
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
        "invalid lint name {name}"
    );
    if [
        "all",
        "pedantic",
        "restriction",
        "nursery",
        "style",
        "correctness",
        "complexity",
        "perf",
        "suspicious",
        "cargo",
        "warnings",
    ]
    .contains(&leaf)
    {
        bail!("lint groups are not curated individual lints: {name}");
    }
    Ok(())
}

pub(crate) fn digest() -> String {
    crate::util::stable_hash(REGISTRY)
}

pub(crate) fn execution_context(root: &std::path::Path) -> Value {
    let environment = inherited_environment();
    let mut files = BTreeMap::new();
    let mut errors = Vec::new();
    for path in configuration_paths(root, &environment) {
        match std::fs::read_to_string(&path) {
            Ok(contents) => {
                files.insert(path.to_string_lossy().into_owned(), digest_text(&contents));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    json!({"registry_digest": digest(), "environment": environment, "configuration_files": files, "read_errors": errors})
}
fn configuration_paths(
    root: &std::path::Path,
    environment: &BTreeMap<String, String>,
) -> BTreeSet<std::path::PathBuf> {
    let mut paths = root
        .ancestors()
        .flat_map(|directory| {
            [
                "Cargo.toml",
                "clippy.toml",
                ".clippy.toml",
                ".cargo/config",
                ".cargo/config.toml",
            ]
            .map(|name| directory.join(name))
        })
        .collect::<BTreeSet<_>>();
    if let Some(directory) = environment.get("CLIPPY_CONF_DIR") {
        paths.extend(["clippy.toml", ".clippy.toml"].map(|name| root.join(directory).join(name)));
    }
    let home = environment
        .get("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            environment
                .get("HOME")
                .map(|home| std::path::PathBuf::from(home).join(".cargo"))
        });
    if let Some(home) = home {
        paths.extend(["config", "config.toml"].map(|name| root.join(&home).join(name)));
    }
    paths
}

fn digest_text(text: &str) -> String {
    crate::util::stable_hash(text)
}

fn inherited_environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.to_str()?;
            let relevant = [
                "PATH",
                "HOME",
                "CARGO_HOME",
                "RUSTUP_HOME",
                "RUSTUP_TOOLCHAIN",
                "RUSTC",
                "RUSTC_WRAPPER",
                "RUSTC_WORKSPACE_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER",
                "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
                "RUSTFLAGS",
                "RUSTDOC",
                "RUSTDOCFLAGS",
                "CARGO_ENCODED_RUSTDOCFLAGS",
                "RUSTC_BOOTSTRAP",
                "CARGO_ENCODED_RUSTFLAGS",
                "CARGO_BUILD_TARGET",
                "CARGO_BUILD_RUSTFLAGS",
                "CLIPPY_CONF_DIR",
            ]
            .contains(&name)
                || ["CARGO_PROFILE_", "CARGO_BUILD_", "CARGO_TARGET_"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
            relevant.then(|| (name.to_owned(), value.to_string_lossy().into_owned()))
        })
        .collect()
}

pub(crate) fn command_arguments(
    config: &crate::config::LensConfig,
    profile: &Profile,
) -> Vec<String> {
    let libraries = profile.target_selection == "libraries";
    let mut arguments = config
        .verification
        .cargo_arguments("clippy", !libraries, false);
    if libraries {
        arguments.push("--lib".into());
    }
    arguments.extend(
        [
            "--message-format=json",
            "--",
            "-D",
            "warnings",
            "-D",
            "unknown_lints",
            "-D",
            "renamed_and_removed_lints",
        ]
        .map(str::to_string),
    );
    for name in &profile.lints {
        arguments.extend(["-W".into(), name.clone()]);
    }
    arguments
}

pub(crate) fn validate_selection(id: Option<&str>) -> Result<()> {
    if let Some(id) = id {
        registry()?.select(id)?;
    }
    Ok(())
}

pub(crate) fn evidence_schema() -> Value {
    json!({"type": "object", "required": ["identity", "profile", "selected_lints", "backend", "execution_attempted", "planned_command", "scope", "local_overrides", "execution_context"],
        "properties": {"identity": {"type": "object", "required": ["id", "version", "registry_id", "registry_version", "registry_digest"]},
            "execution_attempted": {"type": "boolean"}, "planned_command": {"type": "array", "items": {"type": "string"}},
            "selected_lints": {"type": "array", "minItems": 1, "items": {"type": "object", "required": ["name", "registry_entry", "default_level_observed", "requested_level", "local_override_possible"],
                "properties": {"requested_level": {"const": "warn"}, "default_level_observed": {"type": ["string", "null"]}, "local_override_possible": {"type": "boolean"}}}},
            "scope": {"type": "object"}, "local_overrides": {"type": "object"}, "execution_context": {"type": "object"}}})
}

pub(crate) fn selection_schema() -> Result<Value> {
    let registry = registry()?;
    Ok(
        json!({"type": "string", "enum": registry.profiles.iter().map(|profile| &profile.id).collect::<Vec<_>>(),
        "description": "Opt-in versioned lint recommendations; absent preserves baseline commands. Inspect rqlens lint-profiles for exact lints, target scope, exceptions and limits."}),
    )
}

pub(crate) fn inspect(id: Option<&str>) -> Result<Value> {
    let registry = registry()?;
    let profile = id.map(|id| registry.select(id)).transpose()?;
    Ok(
        json!({"registry_digest": crate::util::stable_hash(REGISTRY), "registry": registry,
        "selected_profile": profile}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_finite_and_versioned_and_schema_uses_its_ids() -> Result<()> {
        let registry = registry()?;
        assert_eq!(
            selection_schema()?["enum"].as_array().map(Vec::len),
            Some(registry.profiles.len())
        );
        assert!(registry.select("library-v1").is_ok());
        assert!(registry.select("not-a-profile").is_err());
        assert!(validate_lint_name("clippy::restriction").is_err());
        assert!(validate_lint_name("clippy::pedantic").is_err());
        Ok(())
    }
}
