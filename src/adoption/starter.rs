//! `rqlens init`: a config with every capability that applies turned on,
//! a starter testing manifest, and (with `--ci`) a CI workflow.
use super::Project;
use crate::config::LensConfig;
use crate::util::absolutize;
use anyhow::{Result, bail};
use std::fs;
use std::path::{Path, PathBuf};

/// Starter `rqlens.toml` for `name` at `root`; `config` is a minimal load of
/// the project used to detect what applies, when Cargo metadata is readable.
pub(crate) fn config(name: &str, root: &Path, config: Option<&LensConfig>) -> String {
    let project = config.map_or_else(
        || Project {
            lockfile: root.join("Cargo.lock").is_file(),
            fuzz: root.join("fuzz/Cargo.toml").is_file(),
            ..Project::default()
        },
        Project::detect,
    );
    let (lint_profile, public_api) = if project.published_library {
        ("library-v1", "public_api_backend = \"rustdoc-json-v1\"")
    } else {
        (
            "application-v1",
            "# public_api_backend = \"rustdoc-json-v1\" # publishable libraries only",
        )
    };
    let fuzz_targets = fuzz_targets(root)
        .iter()
        .map(|target| format!("\"{target}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let sanitizers = if project.unsafe_code {
        "\"address\""
    } else {
        ""
    };
    let profiles = if project.msrv {
        "\n# Compatibility with the declared rust-version (run `rqlens profiles`).\n[[profiles.compatibility]]\nid = \"msrv\"\ntoolchain = \"msrv\"\noperation = \"test\"\n"
    } else {
        ""
    };
    let dependencies = on(project.dependencies);
    format!(
        r#"project_name = "{name}"
project_root = "."
# source_roots is optional; Cargo workspace and local path packages are discovered automatically.
# Include non-Rust build/test inputs (files or directories); missing paths make evidence partial.
fingerprint_inputs = []
output_dir = "target/analysis"

[rust]
identity_resolution = "auto"
rust_analyzer = "rust-analyzer"
identity_timeout_seconds = 60
identity_offline = true
# Trusted projects only: execute build scripts and procedural macros for
# identity: false never, true always, "heavy" in `rqlens enforce` and
# `measure --heavy` only.
identity_build_macros = false

# Every capability that applies to this project is on. To decline one, keep
# it here and add a reason under [adoption.opt_out]; `rqlens adoption` shows
# what is in use and `rqlens enforce` fails on undeclined gaps.
[verification]
timeout_seconds = 600
workspace = true
all_targets = true
all_features = false
locked = {locked}
lint_profile = "{lint_profile}"
audit = {dependencies}
deny = {dependencies}
geiger = {dependencies}
unused_dependencies = {dependencies}
unused_dependency_backend = "cargo-shear"
semver = {semver}
{public_api}
feature_matrix = {features}
# Slow tier, run periodically with `rqlens verify --slow` (not on every run):
mutation = true
flaky_test_runs = 3
fuzz_targets = [{fuzz_targets}]
fuzz_seconds = 30
sanitizers = [{sanitizers}] # nightly toolchain
miri = {miri} # nightly toolchain

# Declared behavior owners; see rqlens-testing.toml.
[testing_policy]
manifest = "rqlens-testing.toml"

[adoption]
# Slow checks may age this far (Rust lines changed since they ran) before
# `verify` warns and `enforce` fails.
slow_warn_percent = 10
slow_warn_lines = 500
slow_fail_percent = 25
# [adoption.opt_out]
# design-review = "why this project declines it"
{profiles}
# Cargo-qualified architecture constraints:
# [[architecture.rules]]
# id = "domain-does-not-use-infrastructure"
# from = ["app::lib::domain::**"]
# deny = ["app::lib::infrastructure::**"]
# level = "error"

# Once behaviors declare required owners, make missing ownership an error:
# [policy.rules."rust.testing.required-owner"]
# level = "error"
# max = 0

# Temporary exceptions must be owned, justified, and time-bounded:
# [[policy.waivers]]
# rule_id = "rust.project.license"
# reason = "Owner license decision is pending"
# owner = "project-maintainers"
# expires = "2026-12-31"
"#,
        locked = on(project.lockfile),
        semver = on(project.published_library),
        features = on(project.features),
        miri = on(project.unsafe_code),
    )
}

fn fuzz_targets(root: &Path) -> Vec<String> {
    let mut targets = std::fs::read_dir(root.join("fuzz/fuzz_targets"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .collect::<Vec<_>>();
    targets.sort();
    targets
}

pub(crate) const MANIFEST: &str = r#"# Behavior owners: which tests own which externally important behavior.
# `rqlens measure test-quality` resolves each owner against discovered tests
# and `rqlens measure correctness-run` results. Declarations are reviewed
# claims, not proof; see docs/testing-policy.md.
version = 1
behaviors = []

# [[behaviors]]
# id = "answer"
# description = "The public answer stays correct"
# risks = ["public_contract"]
# requirement = "public API contract"
# scope = "default Cargo host tests"
# expectations = ["answer is 42"]
# real_boundaries = ["public library implementation"]
# reviewer = "maintainer"
# review_revision = "v1"
# required = true
# [behaviors.owner]
# role = "integration"
# rationale = "Calls the real public API"
# tests = [{ package = "my-crate", target = "journey", path = "tests/journey.rs", name = "journey" }]
"#;

/// GitHub Actions: `enforce` on every change; the slow tier weekly. The
/// evidence store is cached so pull requests see when slow checks last ran.
pub(crate) const WORKFLOW: &str = r#"name: rqlens

on:
  pull_request:
  push:
    branches: [main, master]
  schedule:
    - cron: "17 3 * * 1"
  workflow_dispatch:

env:
  CARGO_TERM_COLOR: always

jobs:
  enforce:
    if: github.event_name != 'schedule'
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy, rustfmt, llvm-tools-preview
      - uses: taiki-e/install-action@v2
        with:
          tool: cargo-llvm-cov,cargo-audit,cargo-deny,cargo-hack,cargo-semver-checks,cargo-shear,cargo-geiger
      - run: cargo install --locked --git https://github.com/pmfleming/rust-quality-lens --tag v0.2.0 rust-quality-lens
      - uses: actions/cache/restore@v4
        with:
          path: target/analysis/lens.db
          key: rqlens-slow-${{ github.sha }}
          restore-keys: rqlens-slow-
      - run: rqlens enforce
      - run: rqlens sarif
        if: always()
      - uses: github/codeql-action/upload-sarif@v3
        if: always()
        with:
          sarif_file: target/analysis/rqlens.sarif

  slow:
    if: github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: dtolnay/rust-toolchain@nightly
        with:
          components: clippy, rustfmt, miri, rust-src
      - uses: taiki-e/install-action@v2
        with:
          tool: cargo-mutants,cargo-fuzz
      - run: cargo install --locked --git https://github.com/pmfleming/rust-quality-lens --tag v0.2.0 rust-quality-lens
      - run: rqlens verify --slow
      - run: rqlens adoption
      - uses: actions/cache/save@v4
        with:
          path: target/analysis/lens.db
          key: rqlens-slow-${{ github.sha }}
"#;

fn on(flag: bool) -> &'static str {
    if flag { "true" } else { "false" }
}

/// `rqlens init`: a config with every applicable capability on, a starter
/// testing manifest (kept if present) and, with `ci`, a GitHub workflow.
pub(crate) fn write_default_config(
    path: Option<PathBuf>,
    force: bool,
    ci: bool,
) -> Result<PathBuf> {
    let target = absolutize(path.unwrap_or_else(|| crate::config::CONFIG_FILE_NAME.into()));
    let project_root = target
        .parent()
        .map_or_else(std::env::current_dir, |parent| Ok(parent.to_path_buf()))?;
    let workflow = project_root.join(".github/workflows/rqlens.yml");
    refuse_overwrite(&target, force)?;
    if ci {
        refuse_overwrite(&workflow, force)?;
    }
    let project_name = project_root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    // Load a minimal config first, so Cargo metadata decides what applies.
    write_file(
        &target,
        &format!(
            "project_name = \"{project_name}\"\nproject_root = \".\"\noutput_dir = \"target/analysis\"\n"
        ),
    )?;
    let discovered = crate::config::LensConfig::load(Some(target.clone())).ok();
    write_file(
        &target,
        &config(&project_name, &project_root, discovered.as_ref()),
    )?;
    let manifest = project_root.join("rqlens-testing.toml");
    if !manifest.exists() {
        write_file(&manifest, MANIFEST)?;
        println!("Wrote testing manifest to {}", manifest.display());
    }
    if ci {
        write_file(&workflow, WORKFLOW)?;
        println!("Wrote CI workflow to {}", workflow.display());
    }
    Ok(target)
}

fn refuse_overwrite(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists; pass --force to overwrite it",
            path.display()
        );
    }
    Ok(())
}

fn write_file(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(fs::write(path, text)?)
}
