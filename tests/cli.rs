//! Command behaviour through the real CLI: catalog, schemas, init, review,
//! calibration, telemetry, outcomes and evidence-store locking.
#[path = "support/cli.rs"]
pub mod cli;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Context;
use cli::{
    copy_fixture, fixture_root, json_array, query, query_one, repo_root, rqlens, run, write_files,
};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn calibration_publishes_real_corpus_evidence_without_overwriting_colliding_projects()
-> anyhow::Result<()> {
    let root = fixture_root("calibration-journey")?;
    write_files(
        &root,
        &[
            (
                "single/Cargo.toml",
                "[package]\nname='single'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
            ),
            (
                "single/src/lib.rs",
                "pub fn value(n: u8) -> u8 { if n > 0 { n } else { 1 } }",
            ),
            (
                "workspace/Cargo.toml",
                "[workspace]\nmembers=['crates/a','crates/b']\nresolver='3'\n",
            ),
            (
                "workspace/crates/a/Cargo.toml",
                "[package]\nname='a'\nversion='0.1.0'\nedition='2024'\n",
            ),
            (
                "workspace/crates/a/src/lib.rs",
                "pub fn value() -> u8 { 1 }",
            ),
            (
                "workspace/crates/b/Cargo.toml",
                "[package]\nname='b'\nversion='0.1.0'\nedition='2024'\n[[bin]]\nname='b'\npath='main.rs'\n",
            ),
            ("workspace/crates/b/main.rs", "fn main() {}"),
        ],
    )?;
    let output = root.join("reports");
    let output_arg = output.to_str().context("output path")?;
    let single = format!(" single={} ", root.join("single").display());
    let workspace = format!("workspace/core.v1={}", root.join("workspace").display());
    run(&[
        "calibrate",
        "--project",
        &single,
        "--project",
        &workspace,
        "--output-dir",
        output_arg,
    ])?;
    let report = query(&output, "SELECT * FROM calibration_project")?;
    assert_eq!(report.len(), 2);
    let pooled = query_one(
        &output,
        "SELECT count FROM calibration_distribution WHERE project = '' AND metric = 'function_hotspot_score'",
    )?;
    assert_eq!(pooled["count"], 3);
    for name in ["single", "workspace_core_v1"] {
        let measured = query_one(
            &output.join(name),
            "SELECT complete FROM artifact WHERE tool = 'hotspots'",
        )?;
        assert_eq!(measured["complete"], 1);
    }
    rejected_calibration_preserves_report(&root, &output, &report)
}

fn rejected_calibration_preserves_report(
    root: &Path,
    output: &Path,
    report: &[Value],
) -> anyhow::Result<()> {
    for specs in [
        vec!["missing-separator".to_string()],
        vec![format!("={}", root.join("single").display())],
        vec![
            format!("one/a={}", root.join("single").display()),
            format!("one_a={}", root.join("workspace").display()),
        ],
    ] {
        let mut command = Command::new(rqlens());
        command.env("RQLENS_RUNS_DB", "off");
        command.env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        );
        command.args(["calibrate", "--output-dir"]).arg(output);
        for spec in specs {
            command.args(["--project", &spec]);
        }
        assert!(!command.output()?.status.success());
        assert_eq!(query(output, "SELECT * FROM calibration_project")?, report);
    }
    Ok(())
}

#[test]
fn catalog_lists_board_compatible_tasks() -> anyhow::Result<()> {
    let project = copy_fixture("mini_rust_project")?;
    let config = project.path().join("rqlens.toml");
    let output = run(&["catalog", "--config", &config.to_string_lossy()])?;
    let payload: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(payload["project_name"], "mini-rust-project");
    let ids: Vec<&str> = json_array(&payload["tasks"])?
        .iter()
        .map(|task| task["id"].as_str().context("task ID"))
        .collect::<anyhow::Result<_>>()?;
    assert!(ids.contains(&"quality.escape_hatches"));
    assert!(ids.contains(&"quality.type_health"));
    assert!(ids.contains(&"correctness.catalog"));
    assert!(ids.contains(&"map.architecture"));
    for task in json_array(&payload["tasks"])? {
        assert_eq!(
            task["output_artifacts"],
            serde_json::json!(["target/analysis/lens.db"])
        );
    }

    Ok(())
}

#[test]
fn config_and_evidence_schemas_are_machine_readable() -> anyhow::Result<()> {
    let config: Value = serde_json::from_slice(&run(&["config-schema"])?.stdout)?;
    let properties = &config["properties"];
    assert_eq!(
        properties["rust"]["properties"]["identity_resolution"]["enum"],
        serde_json::json!(["auto", "required", "disabled"])
    );
    assert_eq!(
        properties["policy"]["properties"]["waivers"]["items"]["required"],
        serde_json::json!(["rule_id", "reason", "owner", "expires"])
    );
    assert!(properties["adoption"]["properties"]["opt_out"].is_object());
    // The evidence store's own schema: every table, typed.
    let schema = String::from_utf8(run(&["schema"])?.stdout)?;
    for table in [
        "CREATE TABLE \"function_hotspot\"",
        "CREATE TABLE \"adoption_capability\"",
    ] {
        assert!(schema.contains(table), "{table}");
    }
    Ok(())
}

#[test]
fn init_writes_default_config() -> anyhow::Result<()> {
    let root = repo_root()
        .join("target")
        .join("test-fixtures")
        .join("init-command");
    if root.exists() {
        fs::remove_dir_all(&root).context("old init fixture should be removable")?;
    }
    fs::create_dir_all(&root).context("init fixture dir should be created")?;
    let config_path = root.join("rqlens.toml");
    run(&["init", "--path", &config_path.to_string_lossy(), "--force"])?;
    let text = fs::read_to_string(config_path).context("config should be written")?;
    assert!(text.contains("Cargo workspace and local path packages are discovered automatically"));
    assert!(text.contains("[rust]"));
    assert!(text.contains("[verification]"));

    Ok(())
}

#[test]
fn review_uses_diff_file_scope() -> anyhow::Result<()> {
    let project = copy_fixture("mini_rust_project")?;
    let diff_file = project.path().join("review.diff");
    fs::write(
        &diff_file,
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n",
    )
    .context("diff should be written")?;
    run(&[
        "review",
        "--diff-file",
        &diff_file.to_string_lossy(),
        "--config",
        &project.path().join("rqlens.toml").to_string_lossy(),
    ])?;
    let analysis = project.path().join("target/analysis");
    let run = query_one(&analysis, "SELECT * FROM review_run")?;
    assert!(run["analysis_identity"].is_string());
    assert!(run["coverage_status"].is_string());
    assert_eq!(
        query_one(&analysis, "SELECT path FROM review_file WHERE measured = 1")?["path"],
        "src/lib.rs"
    );
    let change = query_one(&analysis, "SELECT * FROM review_change")?;
    assert_eq!(
        (
            change["path"].as_str(),
            change["start_line"].as_u64(),
            change["end_line"].as_u64()
        ),
        (Some("src/lib.rs"), Some(1), Some(1))
    );
    let tools = query_one(
        &analysis,
        "SELECT COUNT(*) AS n FROM artifact WHERE tool LIKE 'review:%'",
    )?;
    assert!(
        tools["n"].as_u64().is_some_and(|count| count >= 4),
        "{tools}"
    );

    Ok(())
}

#[test]
fn telemetry_command_preserves_observed_operational_evidence() -> anyhow::Result<()> {
    // A private project: never write the repository's own evidence store.
    let project = project::Project::library("telemetry-fixture", "pub fn value() {}\n")?;
    let config = project.config_path();
    let input = project.path().join("telemetry.json");
    fs::write(
        &input,
        serde_json::to_string(&serde_json::json!({
            "window": {"end": time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?},
            "signals": [{
                "id": "api-errors", "kind": "error-rate", "status": "healthy",
                "value": 0.1, "unit": "percent", "source": "test-monitor"
            }]
        }))
        .context("fixture value")?,
    )
    .context("telemetry fixture should be written")?;
    run(&[
        "telemetry",
        "--input",
        &input.to_string_lossy(),
        "--config",
        &config.to_string_lossy(),
    ])?;
    let signal = query_one(
        &project.path().join("target/analysis"),
        "SELECT signal_id, status FROM operational_signal WHERE tool = 'operational-evidence'",
    )?;
    assert_eq!(signal["signal_id"], "api-errors");
    assert_eq!(signal["status"], "healthy");

    Ok(())
}

#[test]
fn a_nested_run_cannot_wait_on_the_store_its_parent_is_writing() -> anyhow::Result<()> {
    // The measured project's tests may run rqlens on the same store while the
    // parent measurement holds the write lock: fail at once, never hang.
    let project = project::Project::library("nested", "pub fn value() {}\n")?;
    let config = project.config_path();
    let store = project.path().join("target/analysis/lens.db");
    let started = std::time::Instant::now();
    let output = Command::new(rqlens())
        .env("RQLENS_RUNS_DB", "off")
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .args(["measure", "hotspots", "--config"])
        .arg(&config)
        .env("RQLENS_ACTIVE_STORE", &store)
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("being written by the rqlens run"));
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
    Ok(())
}

#[test]
fn reviewed_outcome_labels_feed_cross_project_validation() -> anyhow::Result<()> {
    let project = project::Project::library("outcomes", "pub fn f() {}\n")?;
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "fix parser crash",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(project.path())
                .status()?
                .success()
        );
    }
    project.write(
        "labels.json",
        r#"[{"commit": "abc", "kind": "defect", "modules": ["lib"]}]"#,
    )?;
    project.run(&[
        "outcomes",
        "--labels",
        &project.join("labels.json").to_string_lossy(),
    ])?;
    let kinds = project
        .query("SELECT kind, evidence_class FROM repository_outcome ORDER BY evidence_class")?;
    assert_eq!(kinds.len(), 2, "{kinds:?}");
    assert_eq!(kinds[0]["evidence_class"], "repository-inferred");
    assert_eq!(kinds[1]["evidence_class"], "reviewed-label");
    // Without measured map scores the project has labels but nothing to rank.
    let reports = tempfile::tempdir()?;
    run(&[
        "validate",
        "--project",
        &format!("outcomes={}", project.path().display()),
        "--project",
        &format!("missing={}", project.join("absent").display()),
        "--output-dir",
        &reports.path().to_string_lossy(),
    ])?;
    let rows = query(
        reports.path(),
        "SELECT name, status FROM validation_project ORDER BY name",
    )?;
    assert_eq!(rows[0]["status"], "missing-input");
    assert_eq!(rows[1]["status"], "no-scores");
    Ok(())
}
