#[path = "support/project.rs"]
pub mod project;
use anyhow::Context;

use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(config: &Path, complete: bool) -> anyhow::Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command.env("RQLENS_RUNS_DB", "off");
    command.env(
        "RQLENS_CACHE_DIR",
        concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
    );
    command.args(["profiles", "--config"]).arg(config);
    if complete {
        command.arg("--require-complete");
    }
    command.output().context("run profiles CLI")
}

fn fixture() -> anyhow::Result<project::Project> {
    let root = project::Project::empty()?;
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

fn gnu_time_available() -> bool {
    cfg!(target_os = "linux")
        && Command::new("time")
            .arg("--version")
            .output()
            .is_ok_and(|output| {
                output.status.success() && String::from_utf8_lossy(&output.stdout).contains("GNU")
            })
}

fn query(root: &Path, sql: &str) -> anyhow::Result<Vec<Value>> {
    let output = project::command(root, &["query", sql]).output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// `{complete, summary, compatibility, resources: [{.., observations: [{phase, metrics, budgets}]}]}`.
fn report(root: &Path) -> anyhow::Result<Value> {
    let select = |table: &str| {
        query(
            root,
            &format!("SELECT * FROM {table} WHERE tool = 'quality-profiles'"),
        )
    };
    let artifact = select("artifact")?;
    let metrics = select("resource_metric")?;
    let budgets = select("resource_budget")?;
    let observations = select("resource_observation")?;
    let resources = select("resource_result")?
        .into_iter()
        .map(|mut resource| {
            let belongs = |row: &Value, observation: &Value| {
                row["profile_id"] == resource["profile_id"]
                    && row["iteration"] == observation["iteration"]
            };
            resource["observations"] = observations
                .iter()
                .filter(|observation| observation["profile_id"] == resource["profile_id"])
                .map(|observation| {
                    let mut observation = observation.clone();
                    observation["metrics"] = metrics
                        .iter()
                        .filter(|metric| belongs(metric, &observation))
                        .map(|metric| {
                            (
                                metric["metric"].as_str().unwrap_or_default().to_string(),
                                metric["value"].clone(),
                            )
                        })
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                    observation["budgets"] = budgets
                        .iter()
                        .filter(|budget| belongs(budget, &observation))
                        .cloned()
                        .collect::<Vec<_>>()
                        .into();
                    observation
                })
                .collect::<Vec<_>>()
                .into();
            resource
        })
        .collect::<Vec<_>>();
    Ok(serde_json::json!({
        "complete": artifact.first().map(|row| row["complete"] == 1),
        "summary": select("profile_summary")?.first().cloned(),
        "compatibility": select("compatibility_result")?,
        "resources": resources,
    }))
}

#[test]
fn profiles_execute_real_builds_tests_and_fresh_instrumentation() -> anyhow::Result<()> {
    let root = fixture()?;
    let config = root.path().join("rqlens.toml");
    let peak = gnu_time_available();
    fs::write(
        &config,
        format!(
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
        ),
    )?;
    let output = invoke(&config, true)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = report(root.path())?;
    assert_eq!(report["complete"], true);
    assert_eq!(report["summary"]["pass_percent"], 100.0);
    assert_eq!(report["summary"]["compilation_confirmed"], 2);
    assert_eq!(report["summary"]["test_profiles_passed"], 1);
    let build = &report["resources"][0]["observations"];
    assert_eq!(build[0]["phase"], "cold-build");
    assert_eq!(build[1]["phase"], "warm-noop-build");
    assert!(
        build[0]["metrics"]["artifact_bytes"]
            .as_f64()
            .context("fixture value")?
            > 0.0
    );
    assert_eq!(
        build[0]["metrics"]["artifact_bytes"],
        build[1]["metrics"]["artifact_bytes"]
    );
    if peak {
        assert!(build[0]["metrics"]["peak_rss_bytes"].is_number());
    }
    for observation in report["resources"][1]["observations"]
        .as_array()
        .context("fixture value")?
    {
        assert_eq!(observation["metrics"]["allocations"], 2.0);
        assert_eq!(observation["metrics"]["allocated_bytes"], 64.0);
        assert_eq!(observation["budgets"][0]["status"], "healthy");
    }
    Ok(())
}

#[test]
fn skipped_and_failed_profiles_write_evidence_without_passing_silently() -> anyhow::Result<()> {
    let root = fixture()?;
    let config = root.path().join("rqlens.toml");
    fs::write(
        &config,
        "[[profiles.compatibility]]\nid='elsewhere'\nhost_os='another-os'\noperation='test'\n",
    )?;
    assert!(invoke(&config, false)?.status.success());
    assert!(!invoke(&config, true)?.status.success());
    let document = report(root.path())?;
    assert_eq!(document["complete"], false);
    assert_eq!(document["summary"]["pass_percent"], 0.0);
    assert_eq!(document["summary"]["executed_compatibility"], 0);
    fs::write(
        &config,
        "[[profiles.resources]]\nid='budget'\nkind='command'\ncommand=['cargo','run','--quiet']\ninstrumented_metrics=['allocations']\nbudgets={allocations=1}\n",
    )?;
    assert!(!invoke(&config, false)?.status.success());
    let document = report(root.path())?;
    assert_eq!(document["resources"][0]["status"], "failed");
    assert_eq!(
        document["resources"][0]["observations"][0]["budgets"][0]["status"],
        "breached"
    );
    assert_eq!(document["resources"][0]["complete"], 1);
    fs::write(
        &config,
        "[[profiles.compatibility]]\nid='missing'\ntoolchain='9.99.0'\n",
    )?;
    assert!(!invoke(&config, false)?.status.success());
    assert_eq!(
        report(root.path())?["compatibility"][0]["status"],
        "unavailable"
    );
    fs::write(&config, "[[profiles.compatibility]]\nid='broken-build'\n")?;
    fs::write(
        root.path().join("src/lib.rs"),
        "compile_error!(\"deliberate fixture failure\");",
    )?;
    assert!(!invoke(&config, false)?.status.success());
    let document = report(root.path())?;
    assert_eq!(document["compatibility"][0]["status"], "failed");
    assert_eq!(document["compatibility"][0]["compilation_confirmed"], 0);
    assert_eq!(document["compatibility"][0]["complete"], 1);

    Ok(())
}
