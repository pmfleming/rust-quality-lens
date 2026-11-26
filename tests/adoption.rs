//! Adoption: applicable capabilities are expected unless declined with a
//! reason, and slow checks age by how much Rust changed since they ran.
#[path = "support/project.rs"]
mod project;
use anyhow::Result;
use project::Project;
use serde_json::Value;
use std::{collections::BTreeMap, process::Command};

fn git(project: &Project, args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(project.path())
        .status()?;
    anyhow::ensure!(status.success(), "git {args:?}");
    Ok(())
}

/// An unpublished library with 22 Rust lines, committed to Git.
fn fixture(extra: &str) -> Result<Project> {
    let body = (0..20)
        .map(|index| format!("pub fn f{index}() -> u8 {{ {index} }}\n"))
        .collect::<String>();
    let project = Project::library(
        "adoption-fixture",
        &format!("{body}#[test]\nfn works() {{ assert_eq!(f1(), 1); }}\n"),
    )?;
    project
        .write(
            "Cargo.toml",
            "[package]\nname='adoption-fixture'\nversion='0.1.0'\nedition='2024'\npublish=false\n[workspace]\n",
        )?
        .config(extra)?;
    git(&project, &["init", "-q"])?;
    git(&project, &["add", "."])?;
    git(&project, &["commit", "-qm", "initial"])?;
    Ok(project)
}

/// Every capability's adoption row, from one `rqlens adoption` run.
fn adoption(project: &Project) -> Result<BTreeMap<String, Value>> {
    project.run(&["adoption"])?;
    Ok(project
        .query("SELECT * FROM adoption_capability")?
        .into_iter()
        .map(|row| (row["capability"].as_str().unwrap_or_default().into(), row))
        .collect())
}

fn gate(project: &Project) -> Result<Value> {
    let output = project.rqlens(&["check", "--fail-on", "adoption"])?;
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(output.status.success(), report["passed"] == true);
    Ok(report)
}

#[test]
fn applicable_capabilities_are_expected_unless_declined_with_a_reason() -> Result<()> {
    let project = fixture("")?;
    let rows = adoption(&project)?;
    assert_eq!(rows["testing-policy"]["status"], "missing");
    assert_eq!(rows["testing-policy"]["gate"], "fail");
    // Nothing here is publishable, has features, a fuzz crate or unsafe code.
    for id in ["semver", "public-api", "feature-matrix", "fuzz", "miri"] {
        assert_eq!(rows[id]["status"], "not-applicable", "{id}");
    }
    let report = gate(&project)?;
    assert_eq!(report["passed"], false);
    assert!(
        report["input_failures"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|failure| failure["policy"] == "adoption"
                && failure["artifact"] == "testing-policy")
    );

    project
        .config("[adoption.opt_out]\ntesting-policy = 'prototype; owners are declared at 1.0'\n")?;
    let declined = &adoption(&project)?["testing-policy"];
    assert_eq!(declined["status"], "opted-out");
    assert_eq!(declined["gate"], "ok");
    assert_eq!(declined["detail"], "prototype; owners are declared at 1.0");

    for invalid in ["testing-policy = ' '", "no-such-capability = 'reason'"] {
        project.config(&format!("[adoption.opt_out]\n{invalid}\n"))?;
        assert!(
            !project.rqlens(&["adoption"])?.status.success(),
            "{invalid}"
        );
    }
    Ok(())
}

#[test]
fn slow_checks_age_by_changed_rust_lines_since_they_ran() -> Result<()> {
    let project = fixture("[verification]\nflaky_test_runs = 2\n")?;
    let flaky =
        |project: &Project| -> Result<Value> { Ok(adoption(project)?["flaky-tests"].clone()) };
    let never = flaky(&project)?;
    assert_eq!(
        (never["status"].as_str(), never["gate"].as_str()),
        (Some("never-run"), Some("warn"))
    );

    project.run(&["measure", "practices-slow"])?;
    let fresh = flaky(&project)?;
    assert_eq!(
        (fresh["status"].as_str(), fresh["changed_lines"].as_u64()),
        (Some("fresh"), Some(0))
    );

    // 3 of 25 lines (12%) is past the 10% warning, short of the 25% failure.
    let source = project.read("src/lib.rs")?;
    project.write(
        "src/lib.rs",
        &format!("{source}pub fn a() {{}}\npub fn b() {{}}\npub fn c() {{}}\n"),
    )?;
    let aging = flaky(&project)?;
    assert_eq!(
        (
            aging["status"].as_str(),
            aging["gate"].as_str(),
            aging["changed_lines"].as_u64()
        ),
        (Some("aging"), Some("warn"), Some(3))
    );

    // Untracked files count too: 13 of 35 lines is past 25%.
    project
        .write("src/more.rs", &"pub fn x() {}\n".repeat(12))?
        .write("src/lib.rs", &format!("{source}mod more;\n"))?;
    let stale = flaky(&project)?;
    assert_eq!(
        (stale["status"].as_str(), stale["gate"].as_str()),
        (Some("stale"), Some("fail"))
    );
    assert_eq!(gate(&project)?["passed"], false);
    Ok(())
}

#[test]
fn init_turns_on_every_applicable_capability_and_writes_ci() -> Result<()> {
    let project = Project::library(
        "published",
        "pub fn read(pointer: *const u8) -> u8 { unsafe { *pointer } }\n",
    )?;
    project.write(
        "Cargo.toml",
        "[package]\nname='published'\nversion='0.1.0'\nedition='2024'\nrust-version='1.85'\n[features]\nextra=[]\n[workspace]\n",
    )?;
    let init = |force: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
        command.env("RQLENS_RUNS_DB", "off");
        command
            .args(["init", "--ci", "--path"])
            .arg(project.config_path());
        if force {
            command.arg("--force");
        }
        command.output()
    };
    assert!(init(true)?.status.success());
    let text = project.read("rqlens.toml")?;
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
    assert!(project.join("rqlens-testing.toml").is_file());
    let workflow = project.read(".github/workflows/rqlens.yml")?;
    assert!(workflow.contains("rqlens enforce") && workflow.contains("rqlens verify --slow"));
    // The written config loads, and everything applicable is on.
    for (id, row) in adoption(&project)? {
        if row["tier"] == "fast" && id != "design-review" && id != "architecture-rules" {
            assert!(
                matches!(row["status"].as_str(), Some("enabled" | "not-applicable")),
                "{id}: {row}"
            );
        }
    }
    // A second init does not overwrite without --force.
    assert!(!init(false)?.status.success());
    Ok(())
}
