//! An extra executed Clippy check, with registry selection and backend evidence.
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, run};
use crate::config::LensConfig;
use crate::lint_profiles::{Profile, Registry};

mod suppressions;

pub(super) fn check(config: &LensConfig, paths: &[PathBuf]) -> Result<Option<Value>> {
    let Some(id) = config.verification.lint_profile.as_deref() else {
        return Ok(None);
    };
    let registry = crate::lint_profiles::registry()?;
    let profile = registry.select(id)?;
    let arguments = arguments(config, profile);
    let backend = inspect_backend(config);
    let reason = backend.unavailability(profile);
    let attempted = reason.is_none();
    let mut check = if let Some(reason) = reason {
        super::command_check(
            "rust.official.clippy-profile",
            "Selected lint profile could not execute",
            "https://doc.rust-lang.org/clippy/",
            CommandOutcome {
                status: CommandStatus::Unavailable,
                reason: Some(reason),
                ..Default::default()
            },
            Vec::new(),
        )
    } else {
        super::cargo_check(
            config,
            "rust.official.clippy-profile",
            "Selected Clippy profile checks pass",
            arguments.clone(),
            "https://doc.rust-lang.org/clippy/",
            BTreeMap::new(),
        )
    };
    check["lint_profile"] = selection(
        config, paths, &registry, profile, &arguments, &backend, attempted,
    );
    Ok(Some(check))
}

fn arguments(config: &LensConfig, profile: &Profile) -> Vec<String> {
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

struct Backend {
    inventory: CommandOutcome,
    defaults: BTreeMap<String, String>,
    versions: BTreeMap<String, CommandOutcome>,
}
impl Backend {
    fn unavailability(&self, profile: &Profile) -> Option<String> {
        if self.inventory.status != CommandStatus::Passed || !self.inventory.completed() {
            return Some("Clippy lint inventory unavailable/incomplete; no selected profile command executed".into());
        }
        if !self.versions_valid() {
            return Some("Clippy/rustc version evidence unavailable, unknown or inconsistent; no selected profile command executed".into());
        }
        let unsupported = profile
            .lints
            .iter()
            .filter(|name| !self.defaults.contains_key(*name))
            .collect::<Vec<_>>();
        (!unsupported.is_empty()).then(|| format!("unsupported selected lint(s) in active Clippy inventory: {unsupported:?}; no selected profile command executed"))
    }

    fn versions_valid(&self) -> bool {
        if self
            .versions
            .values()
            .any(|outcome| outcome.status != CommandStatus::Passed || !outcome.completed())
        {
            return false;
        }
        let cargo = self.version("cargo_clippy");
        let driver = self.version("clippy_driver");
        cargo
            .strip_prefix("clippy ")
            .and_then(crate::toolchain::parse_version)
            .is_some()
            && cargo == driver
            && self.version("rustc").starts_with("rustc ")
            && crate::toolchain::parse_version(self.version("rustc")).is_some()
    }

    fn matches_tested_release(&self, tested: &Value) -> bool {
        let clippy = self
            .version("clippy_driver")
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        clippy == tested["clippy_version"].as_str().unwrap_or_default()
            && self.version("rustc").split_whitespace().nth(1) == tested["rustc_release"].as_str()
    }

    fn version(&self, name: &str) -> &str {
        self.versions.get(name).map_or("", |outcome| {
            outcome.stdout.lines().next().unwrap_or_default().trim()
        })
    }

    fn evidence(&self) -> Value {
        json!({"versions": self.versions, "inventory": {
            "command": self.inventory.command, "status": self.inventory.status, "exit_code": self.inventory.exit_code,
            "reason": self.inventory.reason, "stderr_tail": self.inventory.stderr_tail,
            "stdout_truncated": self.inventory.stdout_truncated, "stderr_truncated": self.inventory.stderr_truncated,
            "lint_count": self.defaults.len(), "output_digest": crate::util::stable_hash(&self.inventory.stdout)},
            "limitations": ["Inventory/version probes use the project working directory and inherited environment; wrappers/custom Cargo toolchains are not cryptographically attested."]})
    }
}

fn inspect_backend(config: &LensConfig) -> Backend {
    let inventory = command(config, "clippy-driver", &["-W", "help"]);
    let defaults = parse_inventory(&inventory.stdout);
    let versions = [
        ("cargo_clippy", "cargo", vec!["clippy", "--version"]),
        ("clippy_driver", "clippy-driver", vec!["--version"]),
        ("rustc", "rustc", vec!["--version", "--verbose"]),
    ]
    .into_iter()
    .map(|(name, program, args)| (name.into(), command(config, program, &args)))
    .collect();
    Backend {
        inventory,
        defaults,
        versions,
    }
}

fn command(config: &LensConfig, program: &str, args: &[&str]) -> CommandOutcome {
    let args = args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>();
    let mut request = CommandRequest::new(program, &args, &config.project_root);
    request.timeout = Duration::from_secs(config.verification.timeout_seconds.min(15));
    run(request)
}

fn parse_inventory(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            let level = parts.next()?;
            ["allow", "warn", "deny", "forbid"]
                .contains(&level)
                .then(|| (name.replace('-', "_"), level.to_string()))
        })
        .collect()
}

fn selection(
    config: &LensConfig,
    paths: &[PathBuf],
    registry: &Registry,
    profile: &Profile,
    arguments: &[String],
    backend: &Backend,
    attempted: bool,
) -> Value {
    let lints = profile.lints.iter().filter_map(|name| registry.lints.get(name).map(|lint| {
        json!({"name": name, "registry_entry": lint, "default_level_observed": backend.defaults.get(name),
            "requested_level": lint.selected_level, "warning_denial": true, "local_override_possible": true})
    })).collect::<Vec<_>>();
    json!({"identity": registry.identity(profile), "profile": profile, "selected_lints": lints,
        "registry_semantics": registry.semantics, "tested_backend": registry.tested_backend,
        "tested_backend_version_match": backend.matches_tested_release(&registry.tested_backend),
        "backend": backend.evidence(), "execution_attempted": attempted,
        "planned_command": std::iter::once("cargo").chain(arguments.iter().map(String::as_str)).collect::<Vec<_>>(),
        "scope": {"target_selection": profile.target_selection, "workspace": config.verification.workspace,
            "all_targets": profile.target_selection != "libraries" && config.verification.all_targets,
            "all_features": config.verification.all_features, "no_default_features": !config.verification.all_features && config.verification.no_default_features,
            "features": if config.verification.all_features { Vec::<String>::new() } else { config.verification.features.clone() },
            "excluded_packages": if config.verification.workspace { config.verification.exclude.clone() } else { Vec::new() },
            "configured_feature_and_exclude_options": {"features": config.verification.features, "no_default_features": config.verification.no_default_features, "exclude": config.verification.exclude},
            "target": "Cargo host/default or inherited Cargo target configuration; not every platform/feature combination",
            "dependencies": "Cargo dependency lint caps apply; this is not dependency conformance"},
        "execution_context": crate::lint_profiles::execution_context(&config.project_root), "local_overrides": suppressions::inventory(config, paths)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tested_release_ignores_build_metadata_but_not_prerelease_identity() {
        let tested = json!({"clippy_version": "clippy 0.1.95", "rustc_release": "1.95.0"});
        for (rustc, matches) in [
            ("rustc 1.95.0 (build-hash)", true),
            ("rustc 1.95.0-nightly (build-hash)", false),
            ("rustc 1.96.0 (build-hash)", false),
        ] {
            let backend = Backend {
                inventory: CommandOutcome::default(),
                defaults: BTreeMap::new(),
                versions: BTreeMap::from([
                    (
                        "clippy_driver".into(),
                        CommandOutcome {
                            stdout: "clippy 0.1.95 (build-hash)".into(),
                            ..Default::default()
                        },
                    ),
                    (
                        "rustc".into(),
                        CommandOutcome {
                            stdout: rustc.into(),
                            ..Default::default()
                        },
                    ),
                ]),
            };
            assert_eq!(backend.matches_tested_release(&tested), matches, "{rustc}");
        }
    }

    #[test]
    fn lint_inventory_does_not_confuse_groups_or_unknown_names_with_lints() {
        let inventory = parse_inventory(
            "clippy::must-use-candidate allow description\nclippy::all clippy::first, clippy::second\nmissing-debug-implementations allow description\n",
        );
        assert_eq!(
            inventory
                .get("clippy::must_use_candidate")
                .map(String::as_str),
            Some("allow")
        );
        assert!(!inventory.contains_key("clippy::all"));
        assert!(!inventory.contains_key("clippy::not_a_real_lint"));
    }
}
