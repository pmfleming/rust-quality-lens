//! Adoption: applicable capabilities are expected unless declined with a
//! reason, and slow checks age by how much Rust changed since they ran.
#[path = "support/evidence.rs"]
mod evidence;
use anyhow::Result;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn rqlens(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .output()?)
}

fn git(root: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(root)
        .status()?;
    anyhow::ensure!(status.success(), "git {args:?}");
    Ok(())
}

fn fixture(extra: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='adoption-fixture'\nversion='0.1.0'\nedition='2024'\npublish=false\n[workspace]\n",
    )?;
    let body = (0..20)
        .map(|index| format!("pub fn f{index}() -> u8 {{ {index} }}\n"))
        .collect::<String>();
    fs::write(
        root.path().join("src/lib.rs"),
        format!("{body}#[test]\nfn works() {{ assert_eq!(f1(), 1); }}\n"),
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!("[rust]\nidentity_resolution='disabled'\n{extra}"),
    )?;
    git(root.path(), &["init", "-q"])?;
    git(root.path(), &["add", "."])?;
    git(root.path(), &["commit", "-qm", "initial"])?;
    Ok(root)
}

fn capability(root: &Path, id: &str) -> Result<Value> {
    let output = rqlens(root, &["adoption"])?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows = evidence::query(
        &root.join("rqlens.toml"),
        &format!("SELECT * FROM adoption_capability WHERE capability = '{id}'"),
    )?;
    rows.into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no adoption row for {id}"))
}

fn gate(root: &Path) -> Result<Value> {
    let output = rqlens(root, &["check", "--fail-on", "adoption"])?;
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(output.status.success(), report["passed"] == true);
    Ok(report)
}

#[test]
fn applicable_capabilities_are_expected_unless_declined_with_a_reason() -> Result<()> {
    let root = fixture("")?;
    let testing = capability(root.path(), "testing-policy")?;
    assert_eq!(testing["status"], "missing");
    assert_eq!(testing["gate"], "fail");
    // Nothing here is publishable, has features or a fuzz crate.
    for id in ["semver", "public-api", "feature-matrix", "fuzz", "miri"] {
        assert_eq!(
            capability(root.path(), id)?["status"],
            "not-applicable",
            "{id}"
        );
    }
    let report = gate(root.path())?;
    assert_eq!(report["passed"], false);
    assert!(
        report["input_failures"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|failure| failure["policy"] == "adoption"
                && failure["artifact"] == "testing-policy")
    );

    fs::write(
        root.path().join("rqlens.toml"),
        "[rust]\nidentity_resolution='disabled'\n[adoption.opt_out]\ntesting-policy = 'prototype; owners are declared at 1.0'\n",
    )?;
    let declined = capability(root.path(), "testing-policy")?;
    assert_eq!(declined["status"], "opted-out");
    assert_eq!(declined["gate"], "ok");
    assert_eq!(declined["detail"], "prototype; owners are declared at 1.0");

    for invalid in ["testing-policy = ' '", "no-such-capability = 'reason'"] {
        fs::write(
            root.path().join("rqlens.toml"),
            format!("[adoption.opt_out]\n{invalid}\n"),
        )?;
        assert!(
            !rqlens(root.path(), &["adoption"])?.status.success(),
            "{invalid}"
        );
    }
    Ok(())
}

#[test]
fn slow_checks_age_by_changed_rust_lines_since_they_ran() -> Result<()> {
    let root = fixture("[verification]\nflaky_test_runs = 2\n")?;
    let never = capability(root.path(), "flaky-tests")?;
    assert_eq!(never["status"], "never-run");
    assert_eq!(never["gate"], "warn");

    let slow = rqlens(root.path(), &["measure", "practices-slow"])?;
    assert!(
        slow.status.success(),
        "{}",
        String::from_utf8_lossy(&slow.stderr)
    );
    let fresh = capability(root.path(), "flaky-tests")?;
    assert_eq!(fresh["status"], "fresh");
    assert_eq!(fresh["changed_lines"], 0);

    // 3 of 25 lines (12%) is past the 10% warning, short of the 25% failure.
    let lib = root.path().join("src/lib.rs");
    let source = fs::read_to_string(&lib)?;
    fs::write(
        &lib,
        format!("{source}pub fn a() {{}}\npub fn b() {{}}\npub fn c() {{}}\n"),
    )?;
    let aging = capability(root.path(), "flaky-tests")?;
    assert_eq!(aging["status"], "aging");
    assert_eq!(aging["gate"], "warn");
    assert_eq!(aging["changed_lines"], 3);

    fs::write(
        root.path().join("src/more.rs"),
        "pub fn x() {}\n".repeat(12),
    )?;
    fs::write(&lib, format!("{source}mod more;\n"))?;
    let stale = capability(root.path(), "flaky-tests")?;
    assert_eq!(stale["status"], "stale");
    assert_eq!(stale["gate"], "fail");
    assert_eq!(gate(root.path())?["passed"], false);
    Ok(())
}

#[test]
fn init_turns_on_every_applicable_capability_and_writes_ci() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='published'\nversion='0.1.0'\nedition='2024'\nrust-version='1.85'\n[features]\nextra=[]\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("src/lib.rs"),
        "pub fn read(pointer: *const u8) -> u8 { unsafe { *pointer } }\n",
    )?;
    let config = root.path().join("rqlens.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["init", "--ci", "--path"])
        .arg(&config)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&config)?;
    for expected in [
        "semver = true",
        "public_api_backend = \"rustdoc-json-v1\"",
        "feature_matrix = true",
        "lint_profile = \"library-v1\"",
        "miri = true",
        "sanitizers = [\"address\"]",
        "[testing_policy]",
        "[[profiles.compatibility]]",
    ] {
        assert!(text.contains(expected), "missing {expected}:\n{text}");
    }
    assert!(root.path().join("rqlens-testing.toml").is_file());
    let workflow = fs::read_to_string(root.path().join(".github/workflows/rqlens.yml"))?;
    assert!(workflow.contains("rqlens enforce") && workflow.contains("rqlens verify --slow"));
    // The written config loads, and everything applicable is on.
    let missing = capability(root.path(), "testing-policy")?;
    assert_eq!(missing["status"], "enabled");
    for id in [
        "semver",
        "public-api",
        "feature-matrix",
        "lint-profile",
        "audit",
    ] {
        let row = capability(root.path(), id)?;
        assert!(
            matches!(row["status"].as_str(), Some("enabled" | "not-applicable")),
            "{id}: {row}"
        );
    }
    // A second init does not overwrite without --force.
    let again = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["init", "--path"])
        .arg(&config)
        .output()?;
    assert!(!again.status.success());
    Ok(())
}
