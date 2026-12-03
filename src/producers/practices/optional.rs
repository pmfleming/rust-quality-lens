//! Opt-in tool checks: supply chain, unused dependencies, semver, the feature
//! matrix, fuzzing, sanitizers and Miri.
use super::cargo_check;
use super::project::skipped_check;
use crate::config::LensConfig;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn supply_chain_checks(config: &LensConfig) -> Vec<Value> {
    [
        (
            config.verification.audit,
            "rust.security.rustsec",
            "Dependencies have no known RustSec advisories",
            "Dependency advisory scan",
            &["audit"][..],
            "enable verification.audit to require cargo-audit",
            "https://rustsec.org/",
        ),
        (
            config.verification.deny,
            "rust.supply-chain.cargo-deny",
            "Dependency policy passes cargo-deny",
            "Dependency license and source policy",
            &["deny", "check"][..],
            "enable verification.deny to require cargo-deny",
            "https://embarkstudios.github.io/cargo-deny/",
        ),
        (
            config.verification.geiger,
            "rust.supply-chain.unsafe-inventory",
            "Unsafe usage inventory completes for the dependency graph",
            "Dependency unsafe usage inventory",
            &["geiger"][..],
            "enable verification.geiger to require cargo-geiger",
            "https://github.com/geiger-rs/cargo-geiger",
        ),
    ]
    .into_iter()
    .map(
        |(enabled, rule, title, skipped_title, arguments, reason, source)| {
            if enabled {
                cargo_check(
                    config,
                    rule,
                    title,
                    arguments
                        .iter()
                        .map(|argument| (*argument).to_string())
                        .collect(),
                    source,
                    BTreeMap::new(),
                )
            } else {
                skipped_check(rule, skipped_title, reason, source)
            }
        },
    )
    .collect()
}

pub(super) fn unused_dependencies_check(config: &LensConfig) -> Value {
    if !config.verification.unused_dependencies {
        return skipped_check(
            "rust.dependencies.unused",
            "No unused direct dependencies",
            "enable verification.unused_dependencies to require the configured backend",
            "https://github.com/Cargo-Cult/cargo-shear",
        );
    }
    let subcommand = config
        .verification
        .unused_dependency_backend
        .strip_prefix("cargo-")
        .unwrap_or(&config.verification.unused_dependency_backend);
    cargo_check(
        config,
        "rust.dependencies.unused",
        "Configured unused-dependency check passes",
        vec![subcommand.to_string()],
        "https://github.com/Cargo-Cult/cargo-shear",
        BTreeMap::new(),
    )
}

pub(super) fn semver_check(config: &LensConfig) -> Value {
    if !config.verification.semver {
        return skipped_check(
            "rust.api.semver",
            "Public API compatibility",
            "enable verification.semver for release-oriented libraries",
            "https://github.com/obi1kenobi/cargo-semver-checks",
        );
    }
    let mut arguments = vec!["semver-checks".to_string(), "check-release".to_string()];
    if let Some(revision) = &config.verification.semver_baseline_rev {
        arguments.extend(["--baseline-rev".to_string(), revision.clone()]);
    }
    cargo_check(
        config,
        "rust.api.semver",
        "Public API is compatible with the configured baseline",
        arguments,
        "https://github.com/obi1kenobi/cargo-semver-checks",
        BTreeMap::new(),
    )
}

pub(super) fn feature_matrix_check(config: &LensConfig) -> Value {
    if !config.verification.feature_matrix {
        return skipped_check(
            "rust.features.matrix",
            "Cargo feature compatibility matrix",
            "enable verification.feature_matrix to require cargo-hack",
            "https://github.com/taiki-e/cargo-hack",
        );
    }
    let mut arguments = vec![
        "hack".to_string(),
        "check".to_string(),
        "--feature-powerset".to_string(),
    ];
    if config.verification.workspace {
        arguments.push("--workspace".to_string());
    }
    if config.verification.all_targets {
        arguments.push("--all-targets".to_string());
    }
    if config.verification.locked {
        arguments.push("--locked".to_string());
    }
    if config.verification.workspace {
        for package in &config.verification.exclude {
            arguments.extend(["--exclude".to_string(), package.clone()]);
        }
    }
    cargo_check(
        config,
        "rust.features.matrix",
        "Configured Cargo feature combinations compile",
        arguments,
        "https://github.com/taiki-e/cargo-hack",
        BTreeMap::new(),
    )
}

pub(super) fn fuzz_checks(config: &LensConfig) -> Vec<Value> {
    if config.verification.fuzz_targets.is_empty() {
        return vec![skipped_check(
            "rust.safety.fuzz",
            "Configured fuzz targets execute without crashes",
            "configure verification.fuzz_targets to require cargo-fuzz",
            "https://rust-fuzz.github.io/book/cargo-fuzz.html",
        )];
    }
    config
        .verification
        .fuzz_targets
        .iter()
        .map(|target| {
            cargo_check(
                config,
                "rust.safety.fuzz",
                &format!("Fuzz target {target} executes without crashes"),
                vec![
                    "fuzz".to_string(),
                    "run".to_string(),
                    target.clone(),
                    "--".to_string(),
                    format!("-max_total_time={}", config.verification.fuzz_seconds),
                ],
                "https://rust-fuzz.github.io/book/cargo-fuzz.html",
                BTreeMap::new(),
            )
        })
        .collect()
}

pub(super) fn sanitizer_checks(config: &LensConfig) -> Vec<Value> {
    if config.verification.sanitizers.is_empty() {
        return vec![skipped_check(
            "rust.safety.sanitizers",
            "Tests pass under configured compiler sanitizers",
            "configure verification.sanitizers on a supported nightly toolchain",
            "https://doc.rust-lang.org/beta/unstable-book/compiler-flags/sanitizer.html",
        )];
    }
    config
        .verification
        .sanitizers
        .iter()
        .map(|sanitizer| {
            cargo_check(
                config,
                &format!("rust.safety.sanitizer.{sanitizer}"),
                &format!("Tests pass under the {sanitizer} sanitizer"),
                config.verification.cargo_test_arguments(),
                "https://doc.rust-lang.org/beta/unstable-book/compiler-flags/sanitizer.html",
                BTreeMap::from([("RUSTFLAGS".to_string(), format!("-Zsanitizer={sanitizer}"))]),
            )
        })
        .collect()
}

pub(super) fn miri_check(config: &LensConfig) -> Value {
    if !config.verification.miri {
        return skipped_check(
            "rust.safety.miri",
            "Miri undefined-behavior checks",
            "enable verification.miri on a toolchain with the Miri component",
            "https://github.com/rust-lang/miri",
        );
    }
    let mut arguments = vec!["miri".to_string()];
    arguments.extend(config.verification.cargo_test_arguments());
    cargo_check(
        config,
        "rust.safety.miri",
        "Miri finds no undefined behavior in executed tests",
        arguments,
        "https://github.com/rust-lang/miri",
        BTreeMap::new(),
    )
}
