//! How fully a project uses RQL: which capabilities apply, which are on,
//! which were declined with a reason, and how stale periodic checks are.
//!
//! Every applicable capability is expected ("default on"): `verify` warns
//! about gaps and `enforce` fails on them, unless the project declines the
//! capability in `[adoption.opt_out]` with a reason. Slow-tier checks are
//! not required on every run; instead the project may only change so much
//! since they last ran.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::config::LensConfig;

pub(crate) mod starter;
use crate::evidence::Evidence;
use crate::schema::AdoptionCapability;

/// `[adoption]`: reasoned opt-outs and slow-tier change limits.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// Capability id to the reason the project declines it.
    pub(crate) opt_out: BTreeMap<String, String>,
    /// Warn once this share of Rust lines changed since a slow check ran.
    pub(crate) slow_warn_percent: f64,
    /// Warn once this many Rust lines changed since a slow check ran.
    pub(crate) slow_warn_lines: u64,
    /// Fail `enforce` once this share of Rust lines changed since a slow check ran.
    pub(crate) slow_fail_percent: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            opt_out: BTreeMap::new(),
            slow_warn_percent: 10.0,
            slow_warn_lines: 500,
            slow_fail_percent: 25.0,
        }
    }
}

impl Config {
    pub(crate) fn validate(&self) -> Result<()> {
        for (id, reason) in &self.opt_out {
            ensure!(
                CAPABILITIES.iter().any(|capability| capability.id == id),
                "adoption.opt_out names unknown capability {id}"
            );
            ensure!(
                !reason.trim().is_empty(),
                "adoption.opt_out.{id} needs a reason"
            );
        }
        ensure!(
            self.slow_warn_percent > 0.0
                && self.slow_warn_percent <= self.slow_fail_percent
                && self.slow_fail_percent <= 100.0,
            "adoption requires 0 < slow_warn_percent <= slow_fail_percent <= 100"
        );
        Ok(())
    }
}

pub(crate) fn config_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "opt_out": {"type": "object", "description": "Capability id to the reason the project declines it.",
            "propertyNames": {"enum": CAPABILITIES.iter().map(|capability| capability.id).collect::<Vec<_>>()},
            "additionalProperties": {"type": "string", "minLength": 1}},
        "slow_warn_percent": {"type": "number", "exclusiveMinimum": 0, "maximum": 100, "default": 10},
        "slow_warn_lines": {"type": "integer", "minimum": 1, "default": 500},
        "slow_fail_percent": {"type": "number", "exclusiveMinimum": 0, "maximum": 100, "default": 25},
    }})
}

#[derive(Clone, Copy, PartialEq)]
enum Tier {
    /// Runs on every `verify` / `enforce`.
    Fast,
    /// Periodic; tracked by how much the project changed since it ran.
    Slow,
}

/// Where a slow capability's last run is recorded.
#[derive(Clone, Copy)]
struct Freshness {
    tool: &'static str,
    /// The command that refreshes it.
    command: &'static str,
    /// Practice-check rules that must have executed (not been skipped).
    rules: &'static [&'static str],
}

struct Capability {
    id: &'static str,
    tier: Tier,
    /// How to turn it on.
    enable: &'static str,
    enabled: fn(&LensConfig) -> bool,
    /// `Err(reason)` when the capability does not apply to this project.
    applies: fn(&Project) -> Result<(), &'static str>,
    freshness: Option<Freshness>,
}

fn always(_: &Project) -> Result<(), &'static str> {
    Ok(())
}

const CAPABILITIES: &[Capability] = &[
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

/// What the project contains, for deciding which capabilities apply.
#[derive(Default)]
struct Project {
    published_library: bool,
    dependencies: bool,
    features: bool,
    msrv: bool,
    benches: bool,
    lockfile: bool,
    fuzz: bool,
    unsafe_code: bool,
    rust_files: usize,
    rust_lines: u64,
}

impl Project {
    fn detect(config: &LensConfig) -> Self {
        let mut project = Self {
            lockfile: config.project_root.join("Cargo.lock").is_file(),
            fuzz: config.project_root.join("fuzz/Cargo.toml").is_file(),
            ..Self::default()
        };
        if let Some(metadata) = &config.cargo_metadata {
            let members = metadata["workspace_members"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for package in metadata["packages"].as_array().into_iter().flatten() {
                if !members.contains(&package["id"]) {
                    continue;
                }
                let kinds = package["targets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|target| target["kind"].as_array().cloned().unwrap_or_default())
                    .filter_map(|kind| kind.as_str().map(String::from))
                    .collect::<Vec<_>>();
                let library = kinds
                    .iter()
                    .any(|kind| matches!(kind.as_str(), "lib" | "rlib" | "proc-macro"));
                // `publish = false` is an empty registry list; absent means crates.io.
                project.published_library |= library
                    && package["publish"]
                        .as_array()
                        .is_none_or(|registries| !registries.is_empty());
                project.benches |= kinds.iter().any(|kind| kind == "bench");
                project.dependencies |= package["dependencies"]
                    .as_array()
                    .is_some_and(|dependencies| !dependencies.is_empty());
                project.features |= package["features"]
                    .as_object()
                    .is_some_and(|features| !features.is_empty());
                project.msrv |= package["rust_version"].is_string();
            }
        }
        for path in rust_files(config) {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            project.rust_files += 1;
            project.rust_lines +=
                text.lines().filter(|line| !line.trim().is_empty()).count() as u64;
            project.unsafe_code |= has_unsafe(&text);
        }
        project
    }
}

/// Whether the source declares or uses `unsafe` (not merely mentions it).
fn has_unsafe(text: &str) -> bool {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Finder(bool);
    impl<'ast> Visit<'ast> for Finder {
        fn visit_expr_unsafe(&mut self, _: &'ast syn::ExprUnsafe) {
            self.0 = true;
        }
        fn visit_signature(&mut self, signature: &'ast syn::Signature) {
            self.0 |= signature.unsafety.is_some();
        }
        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            self.0 |= item.unsafety.is_some();
            syn::visit::visit_item_impl(self, item);
        }
        fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
            self.0 |= item.unsafety.is_some();
            syn::visit::visit_item_trait(self, item);
        }
        fn visit_item_foreign_mod(&mut self, _: &'ast syn::ItemForeignMod) {
            self.0 = true;
        }
    }
    // Unparseable sources may hide unsafe code: assume they might.
    syn::parse_file(text).map_or(true, |file| {
        let mut finder = Finder::default();
        finder.visit_file(&file);
        finder.0
    })
}

fn rust_files(config: &LensConfig) -> Vec<std::path::PathBuf> {
    config
        .source_roots
        .iter()
        .flat_map(|root| walkdir::WalkDir::new(config.project_root.join(root)))
        .filter_map(|entry| entry.ok())
        .map(walkdir::DirEntry::into_path)
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect()
}

/// The checked-out commit, when the project is a Git work tree.
pub(crate) fn git_revision(root: &Path) -> Option<String> {
    crate::command_runner::checked_output(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root),
        Duration::from_secs(10),
    )
    .ok()
    .map(|output| output.stdout.trim().to_string())
    .filter(|revision| !revision.is_empty())
}

/// Rust lines added or removed since `revision`, including uncommitted and
/// untracked work.
fn changed_rust_lines(root: &Path, revision: &str) -> Option<u64> {
    let git = |args: &[&str]| {
        crate::command_runner::checked_output(
            Command::new("git").args(args).current_dir(root),
            Duration::from_secs(30),
        )
        .ok()
        .map(|output| output.stdout)
    };
    let tracked: u64 = git(&["diff", "--numstat", "--no-renames", revision, "--", "*.rs"])?
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let added = fields.next()?.parse::<u64>().ok()?;
            let removed = fields.next()?.parse::<u64>().ok()?;
            Some(added + removed)
        })
        .sum();
    let untracked: u64 = git(&["ls-files", "--others", "--exclude-standard", "--", "*.rs"])?
        .lines()
        .filter_map(|path| std::fs::read_to_string(root.join(path)).ok())
        .map(|text| text.lines().count() as u64)
        .sum();
    Some(tracked + untracked)
}

/// One capability's evaluation. `gate` is what `enforce` does with it.
fn evaluate_one(
    capability: &Capability,
    config: &LensConfig,
    project: &Project,
    evidence: &Evidence,
) -> AdoptionCapability {
    let tier = match capability.tier {
        Tier::Fast => "fast",
        Tier::Slow => "slow",
    };
    let mut row = AdoptionCapability {
        capability: capability.id.into(),
        tier: tier.into(),
        applicable: true,
        status: "enabled".into(),
        detail: None,
        changed_lines: None,
        changed_percent: None,
        since_revision: None,
        gate: "ok".into(),
    };
    if let Err(reason) = (capability.applies)(project) {
        row.applicable = false;
        row.status = "not-applicable".into();
        row.detail = Some(reason.into());
        return row;
    }
    if let Some(reason) = config.adoption.opt_out.get(capability.id) {
        row.status = "opted-out".into();
        row.detail = Some(reason.clone());
        return row;
    }
    if !(capability.enabled)(config) {
        row.status = "missing".into();
        row.detail = Some(capability.enable.into());
        row.gate = "fail".into();
        return row;
    }
    if let Some(freshness) = capability.freshness {
        slow_freshness(&mut row, freshness, config, project, evidence);
        if row.status == "never-run" {
            row.detail = Some(format!(
                "enabled but never run; run `{}` periodically",
                freshness.command
            ));
        }
    }
    row
}

fn slow_freshness(
    row: &mut AdoptionCapability,
    freshness: Freshness,
    config: &LensConfig,
    project: &Project,
    evidence: &Evidence,
) {
    if !ran(freshness, evidence) {
        // Never running a slow check is a warning; only measured drift fails.
        return set(row, "never-run", "warn", "enabled but never run".into());
    }
    row.since_revision = last_revision(freshness, evidence);
    let Some(changed) = row
        .since_revision
        .as_deref()
        .and_then(|revision| changed_rust_lines(&config.project_root, revision))
    else {
        return set(
            row,
            "unknown-age",
            "warn",
            "no Git revision recorded for the last run".into(),
        );
    };
    let percent = if project.rust_lines == 0 {
        0.0
    } else {
        crate::util::round2(changed as f64 * 100.0 / project.rust_lines as f64)
    };
    row.changed_lines = Some(changed);
    row.changed_percent = Some(percent);
    let limits = &config.adoption;
    let (status, gate) = if percent >= limits.slow_fail_percent {
        ("stale", "fail")
    } else if percent >= limits.slow_warn_percent || changed >= limits.slow_warn_lines {
        ("aging", "warn")
    } else {
        ("fresh", "ok")
    };
    let detail = format!("{changed} Rust lines ({percent}%) changed since it last ran");
    set(row, status, gate, detail);
    if gate == "ok" {
        row.detail = None;
    }
}

fn set(row: &mut AdoptionCapability, status: &str, gate: &str, detail: String) {
    row.status = status.into();
    row.gate = gate.into();
    row.detail = Some(detail);
}

/// Whether the slow tool has evidence in which one of its rules executed.
fn ran(freshness: Freshness, evidence: &Evidence) -> bool {
    if evidence.state(freshness.tool).status == crate::contracts::InputStatus::Missing {
        return false;
    }
    freshness.rules.is_empty()
        || evidence
            .rows::<crate::schema::PracticeCheck>(freshness.tool)
            .unwrap_or_default()
            .iter()
            .any(|check| {
                check.status != "skipped"
                    && freshness
                        .rules
                        .iter()
                        .any(|rule| check.rule_id.starts_with(rule))
            })
}

/// The Git revision the slow tool last ran at.
fn last_revision(freshness: Freshness, evidence: &Evidence) -> Option<String> {
    evidence
        .rows::<crate::schema::ArtifactInput>(freshness.tool)
        .unwrap_or_default()
        .into_iter()
        .find(|input| input.name == "git_revision")
        .and_then(|input| input.text)
}

/// Every capability's adoption state for this project.
pub(crate) fn evaluate(config: &LensConfig, evidence: &Evidence) -> Vec<AdoptionCapability> {
    let project = Project::detect(config);
    CAPABILITIES
        .iter()
        .map(|capability| evaluate_one(capability, config, &project, evidence))
        .collect()
}

/// Policy input failures for `enforce` (`--fail-on adoption`).
pub(crate) fn failures(rows: &[AdoptionCapability]) -> Vec<Value> {
    rows.iter()
        .filter(|row| row.gate == "fail")
        .map(|row| {
            json!({"policy": "adoption", "artifact": row.capability, "status": row.status,
                "reason": row.detail})
        })
        .collect()
}

/// Stores the evaluation under `adoption`. Returns the evidence store path.
pub(crate) fn publish(
    config: &LensConfig,
    rows: Vec<AdoptionCapability>,
) -> Result<std::path::PathBuf> {
    let mut table = crate::measurement::Rows::default();
    table.add(rows);
    crate::measurement::publish(
        config,
        &crate::measurement::InputSnapshot::capture(config),
        &[crate::measurement::Publication::rows(
            "adoption".into(),
            json!({"complete": true, "partial": false, "confidence_scope": "capability_adoption"}),
            table,
        )],
    )
}

/// Human-readable lines for gaps and aging slow checks.
pub(crate) fn warnings(rows: &[AdoptionCapability]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.gate != "ok")
        .map(|row| {
            format!(
                "adoption: {} ({}) is {}: {}",
                row.capability,
                row.tier,
                row.status,
                row.detail.as_deref().unwrap_or_default()
            )
        })
        .collect()
}

/// `rqlens adoption`: evaluate, store and print the capability table.
pub(crate) fn run(config: &LensConfig) -> Result<()> {
    let rows = evaluate(config, &Evidence::load(config)?);
    let applicable = rows.iter().filter(|row| row.applicable).count();
    let in_use = rows
        .iter()
        .filter(|row| row.applicable && !matches!(row.status.as_str(), "missing" | "opted-out"))
        .count();
    println!("{:<20} {:<5} {:<15} detail", "capability", "tier", "status");
    for row in &rows {
        println!(
            "{:<20} {:<5} {:<15} {}",
            row.capability,
            row.tier,
            row.status,
            row.detail.as_deref().unwrap_or_default()
        );
    }
    println!("{in_use} of {applicable} applicable capabilities in use");
    let path = publish(config, rows)?;
    println!("Evidence written to {}", path.display());
    Ok(())
}
