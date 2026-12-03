//! Every RQL capability: when it applies, how it is detected as enabled, and
//! where a slow capability records its last run.
use super::{Project, Tier};
use crate::config::LensConfig;
use anyhow::Result;

/// Where a slow capability's last run is recorded.
#[derive(Clone, Copy)]
pub(super) struct Freshness {
    pub(super) tool: &'static str,
    /// The command that refreshes it.
    pub(super) command: &'static str,
    /// Practice-check rules that must have executed (not been skipped).
    pub(super) rules: &'static [&'static str],
}

pub(super) struct Capability {
    pub(super) id: &'static str,
    pub(super) tier: Tier,
    /// How to turn it on.
    pub(super) enable: &'static str,
    pub(super) enabled: fn(&LensConfig) -> bool,
    /// `Err(reason)` when the capability does not apply to this project.
    pub(super) applies: fn(&Project) -> Result<(), &'static str>,
    pub(super) freshness: Option<Freshness>,
}

pub(super) fn always(_: &Project) -> Result<(), &'static str> {
    Ok(())
}

pub(super) const CAPABILITIES: &[Capability] = &[
    Capability {
        id: "testing-policy",
        tier: Tier::Fast,
        enable: "declare behavior owners in [testing_policy] manifest = \"rqlens-testing.toml\"",
        enabled: |config| config.testing_policy.is_some(),
        applies: always,
        freshness: None,
    },
    Capability {
        id: "lint-profile",
        tier: Tier::Fast,
        enable: "set verification.lint_profile (see `rqlens lint-profiles`)",
        enabled: |config| config.verification.lint_profile.is_some(),
        applies: always,
        freshness: None,
    },
    Capability {
        id: "locked",
        tier: Tier::Fast,
        enable: "set verification.locked = true",
        enabled: |config| config.verification.locked,
        applies: |project| {
            project
                .lockfile
                .then_some(())
                .ok_or("no committed Cargo.lock")
        },
        freshness: None,
    },
    Capability {
        id: "audit",
        tier: Tier::Fast,
        enable: "set verification.audit = true (cargo-audit)",
        enabled: |config| config.verification.audit,
        applies: |project| project.dependencies.then_some(()).ok_or("no dependencies"),
        freshness: None,
    },
    Capability {
        id: "deny",
        tier: Tier::Fast,
        enable: "set verification.deny = true (cargo-deny)",
        enabled: |config| config.verification.deny,
        applies: |project| project.dependencies.then_some(()).ok_or("no dependencies"),
        freshness: None,
    },
    Capability {
        id: "geiger",
        tier: Tier::Fast,
        enable: "set verification.geiger = true (cargo-geiger)",
        enabled: |config| config.verification.geiger,
        applies: |project| project.dependencies.then_some(()).ok_or("no dependencies"),
        freshness: None,
    },
    Capability {
        id: "unused-dependencies",
        tier: Tier::Fast,
        enable: "set verification.unused_dependencies = true",
        enabled: |config| config.verification.unused_dependencies,
        applies: |project| project.dependencies.then_some(()).ok_or("no dependencies"),
        freshness: None,
    },
    Capability {
        id: "semver",
        tier: Tier::Fast,
        enable: "set verification.semver = true (cargo-semver-checks)",
        enabled: |config| config.verification.semver,
        applies: |project| {
            project
                .published_library
                .then_some(())
                .ok_or("no publishable library")
        },
        freshness: None,
    },
    Capability {
        id: "public-api",
        tier: Tier::Fast,
        enable: "set verification.public_api_backend = \"rustdoc-json-v1\"",
        enabled: |config| {
            config.verification.public_api || config.verification.public_api_backend.is_some()
        },
        applies: |project| {
            project
                .published_library
                .then_some(())
                .ok_or("no publishable library")
        },
        freshness: None,
    },
    Capability {
        id: "feature-matrix",
        tier: Tier::Fast,
        enable: "set verification.feature_matrix = true (cargo-hack)",
        enabled: |config| config.verification.feature_matrix,
        applies: |project| project.features.then_some(()).ok_or("no Cargo features"),
        freshness: None,
    },
    Capability {
        id: "architecture-rules",
        tier: Tier::Fast,
        enable: "declare [[architecture.rules]]",
        enabled: |config| !config.architecture.rules.is_empty(),
        applies: |project| {
            (project.rust_files > 1)
                .then_some(())
                .ok_or("a single module")
        },
        freshness: None,
    },
    Capability {
        id: "design-review",
        tier: Tier::Fast,
        enable: "declare [design_review] requirements and record human reviews",
        enabled: |config| config.design_review.is_some(),
        applies: always,
        freshness: None,
    },
    Capability {
        id: "mutation",
        tier: Tier::Slow,
        enable: "set verification.mutation = true (cargo-mutants), run `rqlens verify --slow`",
        enabled: |config| config.verification.mutation,
        applies: always,
        freshness: Some(Freshness {
            tool: "practices-slow",
            command: "rqlens verify --slow",
            rules: &["rust.tests.mutation"],
        }),
    },
    Capability {
        id: "flaky-tests",
        tier: Tier::Slow,
        enable: "set verification.flaky_test_runs = 3, run `rqlens verify --slow`",
        enabled: |config| config.verification.flaky_test_runs > 1,
        applies: always,
        freshness: Some(Freshness {
            tool: "practices-slow",
            command: "rqlens verify --slow",
            rules: &["rust.tests.flaky-repeat"],
        }),
    },
    Capability {
        id: "miri",
        tier: Tier::Slow,
        enable: "set verification.miri = true, run `rqlens verify --slow` on nightly",
        enabled: |config| config.verification.miri,
        applies: |project| project.unsafe_code.then_some(()).ok_or("no unsafe code"),
        freshness: Some(Freshness {
            tool: "practices-slow",
            command: "rqlens verify --slow",
            rules: &["rust.safety.miri"],
        }),
    },
    Capability {
        id: "sanitizers",
        tier: Tier::Slow,
        enable: "set verification.sanitizers = [\"address\"], run `rqlens verify --slow` on nightly",
        enabled: |config| !config.verification.sanitizers.is_empty(),
        applies: |project| project.unsafe_code.then_some(()).ok_or("no unsafe code"),
        freshness: Some(Freshness {
            tool: "practices-slow",
            command: "rqlens verify --slow",
            rules: &["rust.safety.sanitizer"],
        }),
    },
    Capability {
        id: "fuzz",
        tier: Tier::Slow,
        enable: "set verification.fuzz_targets, run `rqlens verify --slow`",
        enabled: |config| !config.verification.fuzz_targets.is_empty(),
        applies: |project| project.fuzz.then_some(()).ok_or("no fuzz/ crate"),
        freshness: Some(Freshness {
            tool: "practices-slow",
            command: "rqlens verify --slow",
            rules: &["rust.safety.fuzz"],
        }),
    },
    Capability {
        id: "profiles",
        tier: Tier::Slow,
        enable: "declare [[profiles.compatibility]] for the MSRV, run `rqlens profiles`",
        enabled: |config| {
            !config.profiles.compatibility.is_empty() || !config.profiles.resources.is_empty()
        },
        applies: |project| project.msrv.then_some(()).ok_or("no declared rust-version"),
        freshness: Some(Freshness {
            tool: "quality-profiles",
            command: "rqlens profiles",
            rules: &[],
        }),
    },
    Capability {
        id: "benchmarks",
        tier: Tier::Slow,
        enable: "run `rqlens performance`",
        // Running the command is the opt-in; applicability decides whether it is expected.
        enabled: |_| true,
        applies: |project| project.benches.then_some(()).ok_or("no bench targets"),
        freshness: Some(Freshness {
            tool: "performance",
            command: "rqlens performance",
            rules: &[],
        }),
    },
];
