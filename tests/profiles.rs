#[path = "support/project.rs"]
pub mod project;
use anyhow::{Context, Result};
use project::Project;
use serde_json::{Value, json};
use std::process::Command;

fn fixture() -> Result<Project> {
    let root = Project::empty()?;
    root.write(
        "Cargo.toml",
        "[package]\nname='profile-fixture'\nversion='0.1.0'\nedition='2024'\nrust-version='1.95'\n[features]\nextra=[]\n",
    )?;
    root.write(
        "src/lib.rs",
        "pub fn answer() -> u32 { 42 } #[test] fn works() { assert_eq!(answer(), 42); }",
    )?;
    // Synthetic backend counters exercise the report protocol, not an allocator claim.
    root.write(
        "src/main.rs",
        r###"fn main() {
        if let Ok(path) = std::env::var("RQLENS_RESOURCE_REPORT") {
            std::fs::write(path, r##"{"schema_version":1,"metrics":{"allocations":2,"allocated_bytes":64}}"##).unwrap();
        }
    }"###,
    )?;
    Ok(root)
}

/// `rqlens profiles` with `config`, optionally requiring complete evidence,
/// which must succeed exactly when `success` says.
fn profiles(root: &Project, config: &str, complete: bool, success: bool) -> Result<()> {
    root.write("rqlens.toml", config)?;
    let args = if complete {
        &["profiles", "--require-complete"][..]
    } else {
        &["profiles"]
    };
    root.expect(args, success)?;
    Ok(())
}

/// The single row of `table` the profiles run published.
fn row(root: &Project, table: &str) -> Result<Value> {
    root.row(&format!(
        "SELECT * FROM {table} WHERE tool = 'quality-profiles'"
    ))
}

fn gnu_time_available() -> bool {
    cfg!(target_os = "linux")
        && Command::new("time")
            .arg("--version")
            .output()
            .is_ok_and(|output| {
                output.status.success() && String::from_utf8_lossy(&output.stdout).contains("GNU")
            })
}

#[test]
fn profiles_execute_real_builds_tests_and_fresh_instrumentation() -> Result<()> {
    let root = fixture()?;
    let peak = gnu_time_available();
    let config = format!(
        r#"
[rust]
identity_resolution = "disabled"
[[profiles.compatibility]]
id = "active-tests"
operation = "test"
features = ["extra"]
[[profiles.compatibility]]
id = "minimum"
toolchain = "msrv"
no_default_features = true
[[profiles.resources]]
id = "release-build"
kind = "build"
release = true
peak_rss = {peak}
[[profiles.resources]]
id = "instrumented"
kind = "command"
command = ["cargo", "run", "--quiet"]
runs = 2
instrumented_metrics = ["allocations", "allocated_bytes"]
budgets = {{ allocations = 2 }}
"#
    );
    profiles(&root, &config, true, true)?;
    assert_eq!(row(&root, "artifact")?["complete"], 1);
    let summary = row(&root, "profile_summary")?;
    assert_eq!(summary["pass_percent"], 100.0);
    assert_eq!(summary["compilation_confirmed"], 2);
    assert_eq!(summary["test_profiles_passed"], 1);
    let build = root.query(
        "SELECT o.phase, m.value FROM resource_observation o JOIN resource_metric m \
         USING (tool, profile_id, iteration) WHERE o.profile_id = 'release-build' \
         AND m.metric = 'artifact_bytes' ORDER BY o.iteration",
    )?;
    let phases = build
        .iter()
        .map(|row| row["phase"].clone())
        .collect::<Vec<_>>();
    assert_eq!(phases, [json!("cold-build"), json!("warm-noop-build")]);
    assert!(build[0]["value"].as_f64().context("artifact bytes")? > 0.0);
    assert_eq!(build[0]["value"], build[1]["value"]);
    if peak {
        let rss = root.row(
            "SELECT value FROM resource_metric WHERE profile_id = 'release-build' \
             AND metric = 'peak_rss_bytes' ORDER BY iteration",
        )?;
        assert!(rss["value"].is_number());
    }
    let instrumented = root.query(
        "SELECT m.metric, m.value, b.status FROM resource_metric m JOIN resource_budget b \
         USING (tool, profile_id, iteration) WHERE m.profile_id = 'instrumented' \
         AND m.metric IN ('allocations', 'allocated_bytes')",
    )?;
    let count = |metric: &str| {
        instrumented
            .iter()
            .filter(|row| row["metric"] == metric)
            .count()
    };
    assert!(count("allocations") > 0 && count("allocations") == count("allocated_bytes"));
    for row in instrumented {
        let expected = if row["metric"] == "allocations" {
            2.0
        } else {
            64.0
        };
        assert_eq!(row["value"], expected, "{row}");
        assert_eq!(row["status"], "healthy");
    }
    Ok(())
}

#[test]
fn skipped_and_failed_profiles_write_evidence_without_passing_silently() -> Result<()> {
    let root = fixture()?;
    let elsewhere =
        "[[profiles.compatibility]]\nid='elsewhere'\nhost_os='another-os'\noperation='test'\n";
    profiles(&root, elsewhere, false, true)?;
    profiles(&root, elsewhere, true, false)?;
    assert_eq!(row(&root, "artifact")?["complete"], 0);
    let summary = row(&root, "profile_summary")?;
    assert_eq!(summary["pass_percent"], 0.0);
    assert_eq!(summary["executed_compatibility"], 0);
    profiles(
        &root,
        "[[profiles.resources]]\nid='budget'\nkind='command'\ncommand=['cargo','run','--quiet']\ninstrumented_metrics=['allocations']\nbudgets={allocations=1}\n",
        false,
        false,
    )?;
    let resource = row(&root, "resource_result")?;
    assert_eq!(resource["status"], "failed");
    assert_eq!(resource["complete"], 1);
    let budget = root.row("SELECT status FROM resource_budget ORDER BY iteration")?;
    assert_eq!(budget["status"], "breached");
    let missing = "[[profiles.compatibility]]\nid='missing'\ntoolchain='9.99.0'\n";
    profiles(&root, missing, false, false)?;
    assert_eq!(row(&root, "compatibility_result")?["status"], "unavailable");
    root.write(
        "src/lib.rs",
        "compile_error!(\"deliberate fixture failure\");",
    )?;
    profiles(
        &root,
        "[[profiles.compatibility]]\nid='broken-build'\n",
        false,
        false,
    )?;
    let compatibility = row(&root, "compatibility_result")?;
    assert_eq!(compatibility["status"], "failed");
    assert_eq!(compatibility["compilation_confirmed"], 0);
    assert_eq!(compatibility["complete"], 1);
    Ok(())
}
