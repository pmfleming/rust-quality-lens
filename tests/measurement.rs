//! Measurement contracts through the real CLI: what each producer publishes
//! for fixture projects, and how policy and the map read it.
#[path = "support/cli.rs"]
pub mod cli;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Context;
use cli::{copy_fixture, fixture_root, measure_fixture, query, query_one, run, write_files};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn write_architecture_fixture(name: &str, artifacts: bool) -> anyhow::Result<PathBuf> {
    let root = fixture_root(name)?;
    write_files(
        &root,
        &[
            (
                "rqlens.toml",
                &format!(
                    "project_name = \"{name}\"\nproject_root = \".\"\nsource_roots = [\"src\"]\noutput_dir = \"target/analysis\"\n"
                ),
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"arch-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
            ),
            ("src/lib.rs", "pub mod domain;\npub mod service;\n"),
            (
                "src/domain.rs",
                "use crate::service::run;\npub fn value() -> i32 { run() }\n",
            ),
            (
                "src/service.rs",
                "use crate::domain::value;\npub fn run() -> i32 { value() }\n",
            ),
        ],
    )?;
    if artifacts {
        let config = root.join("rqlens.toml");
        let config = config.to_str().context("fixture value")?;
        for tool in ["hotspots", "correctness-run", "locality", "leverage"] {
            measure_fixture(tool, config)?;
        }
    }
    Ok(root)
}

fn write_entrypoint_fixture(name: &str) -> anyhow::Result<PathBuf> {
    let root = fixture_root(name)?;
    fs::create_dir_all(root.join("tools/custom")).context("entrypoint tools should be created")?;
    fs::write(
        root.join("rqlens.toml"),
        format!(
            r#"project_name = "{name}"
project_root = "."
output_dir = "target/analysis"
"#
        ),
    )
    .context("entrypoint config should be written")?;
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "entrypoint-fixture"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "custom-tool"
path = "tools/custom.rs"

[workspace]
"#,
    )
    .context("entrypoint manifest should be written")?;
    fs::write(
        root.join("src").join("lib.rs"),
        "pub mod domain;\npub mod service;\n",
    )
    .context("entrypoint lib should be written")?;
    fs::write(
        root.join("src").join("domain.rs"),
        "pub fn value() -> i32 { 1 }\n",
    )
    .context("entrypoint domain should be written")?;
    fs::write(
        root.join("src").join("service.rs"),
        "use crate::domain::value;\npub fn run() -> i32 { value() }\n",
    )
    .context("entrypoint service should be written")?;
    let entrypoint = r#"
use crate::domain::value;
use crate::service::run;

fn main() {
    let first = parse();
    let second = execute();
    report(first + second);
}

fn parse() -> i32 {
    value()
}

fn execute() -> i32 {
    run()
}

fn report(value: i32) {
    println!("{}", value);
}
"#;
    fs::write(root.join("src/main.rs"), entrypoint).context("default bin should be written")?;
    fs::write(
        root.join("tools/custom.rs"),
        format!("\nmod child;\n{entrypoint}"),
    )
    .context("custom bin should be written")?;
    fs::write(
        root.join("tools/custom/child.rs"),
        "pub fn custom_child() -> i32 { 1 }\n",
    )
    .context("custom bin child module should be written")?;
    Ok(root)
}

fn map_node(analysis: &Path, id: &str) -> anyhow::Result<Value> {
    query_one(
        analysis,
        &format!("SELECT * FROM map_node WHERE id = '{id}' OR module_key = '{id}'"),
    )
    .context("node should exist")
}

#[test]
fn structural_cohesion_is_published_with_explicit_scope() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='cohesion-fixture'\nversion='0.1.0'\nedition='2024'\n",
    )?;
    fs::write(
        root.path().join("src/lib.rs"),
        "pub struct State { x: i32, y: i32 } impl State { pub fn x(&self) -> i32 { self.x } pub fn y(&self) -> i32 { self.y } }",
    )?;
    let config = root.path().join("rqlens.toml");
    fs::write(&config, "[rust]\nidentity_resolution='disabled'\n")?;
    run(&[
        "measure",
        "module-cohesion",
        "--config",
        config.to_str().context("fixture value")?,
    ])?;
    let analysis = root.path().join("target/analysis");
    let summary = query_one(&analysis, "SELECT * FROM cohesion_summary")?;
    assert_eq!(summary["entropy_model_version"], 2);
    assert!(summary["total_changed_lines"].is_null());
    assert!(summary["change_entropy"].is_null());
    assert!(summary["history_error"].is_string());
    assert!(
        query_one(&analysis, "SELECT changed_lines FROM module_cohesion")?["changed_lines"]
            .is_null()
    );
    let row = query_one(&analysis, "SELECT * FROM type_cohesion")?;
    assert_eq!(row["field_sharing_percent"], 0.0);
    assert_eq!(row["component_count"], 2);
    assert_eq!(row["complete"], 1);
    // Without Git history the maintenance part, and so the artifact, is partial.
    assert!(query(&analysis, "SELECT * FROM maintenance_window")?.is_empty());
    assert_eq!(
        query_one(
            &analysis,
            "SELECT complete FROM artifact WHERE tool = 'module-cohesion'"
        )?["complete"],
        0
    );

    Ok(())
}

#[test]
fn measurement_bundle_preserves_contracts_scores_and_attribution() -> anyhow::Result<()> {
    let project = copy_fixture("mini_rust_project")?;
    let config = project.path().join("rqlens.toml");
    let analysis = measure_fixture("all", &config.to_string_lossy())?;
    generated_artifacts_keep_expected_top_level_shapes(&analysis)?;
    normalized_measurements_match_golden_snapshot(&analysis)?;
    map_captures_direct_module_path_dependency(&analysis)?;
    let unconsumed = query_one(
        &analysis,
        "SELECT public_surface, leverage_score FROM leverage WHERE module_key = 'lib'",
    )
    .context("fixture root has no incoming dependencies")?;
    assert!(
        unconsumed["public_surface"]
            .as_u64()
            .is_some_and(|count| count > 0)
    );
    assert_eq!(unconsumed["leverage_score"], 0.0);
    let observed = query(
        &analysis,
        "SELECT reach, raw, leverage_score, contribution FROM leverage l JOIN score_component c \
         ON l.module_id = c.subject WHERE c.kind = 'leverage:observed-reuse' ORDER BY reach DESC",
    )?;
    assert!(!observed.is_empty());
    for row in observed {
        assert_eq!(row["raw"].as_f64(), row["reach"].as_f64());
        assert_eq!(row["contribution"], row["leverage_score"]);
    }
    correctness_writes_review_and_test_catalog(&analysis)?;
    hotspots_report_syntax_fact_confidence(&analysis)?;

    Ok(())
}

/// Every tool published complete rows. Column presence and types are the
/// store's STRICT schema; this checks the rows that tie tools together.
fn generated_artifacts_keep_expected_top_level_shapes(analysis: &Path) -> anyhow::Result<()> {
    let api = query_one(
        analysis,
        "SELECT complete, input_digest FROM artifact WHERE tool = 'api-health'",
    )?;
    assert_eq!(api["complete"], 1);
    assert_ne!(api["input_digest"], "");
    for table in [
        "api_documentation",
        "test_run",
        "map_node",
        "map_edge",
        "map_input",
    ] {
        let rows = query(analysis, &format!("SELECT * FROM {table} LIMIT 1"))?;
        assert!(!rows.is_empty(), "{table}");
    }
    // Each function and module score is explained by four components and
    // comes with its Halstead counts.
    let function = query_one(
        analysis,
        "SELECT qualified_name FROM function_hotspot LIMIT 1",
    )?;
    let module = query_one(analysis, "SELECT path FROM module_hotspot LIMIT 1")?;
    for (kind, subject) in [
        ("function", &function["qualified_name"]),
        ("module", &module["path"]),
    ] {
        let explained = format!(
            "SELECT (SELECT COUNT(*) FROM score_component WHERE tool = 'hotspots' AND kind = '{kind}' AND subject = {subject}) AS components, \
             (SELECT COUNT(*) FROM halstead WHERE kind = '{kind}' AND subject = {subject}) AS halstead"
        );
        let counts = query_one(analysis, &explained)?;
        assert_eq!(
            (counts["components"].as_u64(), counts["halstead"].as_u64()),
            (Some(4), Some(1)),
            "{kind}"
        );
    }
    Ok(())
}

fn normalized_measurements_match_golden_snapshot(analysis: &Path) -> anyhow::Result<()> {
    let hotspots = query(
        analysis,
        "SELECT module_key, max_function_score, p95_function_score, score FROM module_hotspot",
    )?;
    let edges = query(
        analysis,
        "SELECT source, target FROM map_edge WHERE kind = 'dependency'",
    )?;
    let normalized = serde_json::json!({
        "hotspots": hotspots,
        "dependency_edges": edges.iter().map(|edge| serde_json::json!([edge["source"], edge["target"]])).collect::<Vec<_>>(),
    });
    let expected: Value = serde_json::from_str(include_str!("snapshots/mini_metrics.json"))
        .context("metric snapshot should parse")?;
    assert_eq!(normalized, expected);

    Ok(())
}

#[test]
fn golden_fixture_preserves_type_ownership_and_test_attribution() -> anyhow::Result<()> {
    let project = copy_fixture("golden_rust_project")?;
    let config = project.path().join("rqlens.toml");
    let analysis = measure_fixture("type-health", &config.to_string_lossy())?;
    measure_fixture("correctness", &config.to_string_lossy())?;
    correctness_attributes_inline_tests_to_production_modules(&analysis)?;
    let rows = query(&analysis, "SELECT * FROM type_health")?;
    let alpha = rows
        .iter()
        .find(|item| item["qualified_name"] == "alpha::Config")
        .context("fixture value")?;
    let beta = rows
        .iter()
        .find(|item| item["qualified_name"] == "beta::Config")
        .context("fixture value")?;
    // This fixture includes unexpanded item/test macros: preserve known joins,
    // but do not present source observations as complete type inventories.
    assert_eq!(alpha["observed_method_count"], 1);
    assert_eq!(beta["observed_method_count"], 2);
    for row in &rows {
        assert!(row["method_count"].is_null());
        assert!(row["structural_risk"].is_null());
    }
    assert_eq!(
        query_one(
            &analysis,
            "SELECT complete FROM artifact WHERE tool = 'type-health'"
        )?["complete"],
        0
    );
    assert!(rows.iter().any(|item| item["qualified_name"] == "domain::TupleConfig"
        && item["shape"] == "tuple"));
    let domain = rows
        .iter()
        .find(|item| item["qualified_name"] == "domain::Config")
        .context("fixture value")?;
    assert_eq!(domain["observed_method_count"], 1);
    assert_eq!(domain["observed_impl_file_count"], 1);
    assert!(
        domain["impl_files"]
            .as_str()
            .context("fixture value")?
            .ends_with("src/service.rs")
    );

    Ok(())
}

fn map_captures_direct_module_path_dependency(analysis: &Path) -> anyhow::Result<()> {
    let artifact = query_one(analysis, "SELECT model_id FROM artifact WHERE tool = 'map'")?;
    assert_eq!(artifact["model_id"], "rqlens.architecture_risk");
    let edges = query(
        analysis,
        "SELECT source, target FROM map_edge WHERE kind = 'dependency'",
    )?;
    assert!(edges.contains(&serde_json::json!({
        "source": "mini-rust-project::mini_rust_project::lib",
        "target": "mini-rust-project::mini_rust_project::math",
    })));

    Ok(())
}

#[test]
fn map_distinguishes_missing_and_complete_artifact_evidence() -> anyhow::Result<()> {
    for (name, complete) in [
        ("arch-missing-artifacts", false),
        ("arch-complete-artifacts", true),
    ] {
        let fixture = write_architecture_fixture(name, complete)?;
        let config = fixture.join("rqlens.toml").to_string_lossy().to_string();
        let analysis = measure_fixture("map", &config)?;
        if complete {
            map_scores_git_cycles_and_layer_violations(&analysis)?;
        } else {
            map_reports_missing_artifacts_as_unknown_metrics(&analysis)?;
        }
    }
    Ok(())
}

fn map_reports_missing_artifacts_as_unknown_metrics(analysis: &Path) -> anyhow::Result<()> {
    let input = query_one(
        analysis,
        "SELECT status FROM map_input WHERE name = 'hotspots'",
    )?;
    assert_eq!(input["status"], "missing");
    let artifact = query_one(analysis, "SELECT complete FROM artifact WHERE tool = 'map'")?;
    assert_eq!(artifact["complete"], 0);
    let service = map_node(analysis, "service")?;
    assert!(service["total_score"].is_null());
    assert!(service["unknown_metrics"].as_str().is_some_and(|metrics| {
        metrics
            .split(',')
            .any(|metric| metric == "maintainability_risk")
    }));

    Ok(())
}

fn map_scores_git_cycles_and_layer_violations(analysis: &Path) -> anyhow::Result<()> {
    let input = query_one(
        analysis,
        "SELECT status FROM map_input WHERE name = 'hotspots'",
    )?;
    assert_eq!(input["status"], "available");
    let domain = map_node(analysis, "domain")?;
    assert_eq!(domain["layer_violation_count"], 1);
    assert_eq!(domain["cycle_member"], 1);
    assert!(
        domain["architectural_risk"]
            .as_f64()
            .context("fixture value")?
            >= 140.0
    );
    assert!(domain["total_score"].as_f64().is_some());
    assert!(domain["commit_count"].as_u64().is_some());
    let service = map_node(analysis, "service")?;
    assert!(service["total_score"].as_f64().is_some());
    assert_eq!(service["unknown_metrics"], "");

    Ok(())
}

#[test]
fn entrypoints_are_visible_and_discounted_in_outputs() -> anyhow::Result<()> {
    let fixture = write_entrypoint_fixture("entrypoint-awareness")?;
    let config = fixture.join("rqlens.toml").to_string_lossy().to_string();
    for tool in [
        "hotspots",
        "correctness",
        "locality",
        "leverage",
        "clones",
        "map",
    ] {
        run(&["measure", tool, "--config", &config])?;
    }

    let analysis = fixture.join("target/analysis");
    validate_entrypoint_topology(&analysis)?;
    validate_entrypoint_clones(&analysis)?;
    validate_entrypoint_review(&fixture, &config, &analysis)
}

fn validate_entrypoint_topology(analysis: &Path) -> anyhow::Result<()> {
    let main_locality = query_one(
        analysis,
        "SELECT target_kind, entrypoint_kind, is_entrypoint FROM locality WHERE module_key = 'main'",
    )
    .context("main entrypoint should have locality row")?;
    assert_eq!(main_locality["target_kind"], "bin");
    assert_eq!(main_locality["entrypoint_kind"], "bin");
    assert_eq!(main_locality["is_entrypoint"], 1);

    let main = map_node(analysis, "main")?;
    assert_eq!(main["target_kind"], "bin");
    assert_eq!(main["entrypoint_kind"], "bin");
    assert_eq!(main["is_entrypoint"], 1);
    let custom = map_node(analysis, "custom")?;
    assert_eq!(custom["target_kind"], "bin");
    assert_eq!(custom["entrypoint_kind"], "bin");
    assert_eq!(custom["is_entrypoint"], 1);
    let custom_child = map_node(analysis, "custom::child")?;
    assert_eq!(custom_child["target_name"], "custom-tool");
    assert_eq!(custom_child["module_key"], "custom::child");
    Ok(())
}

fn validate_entrypoint_clones(analysis: &Path) -> anyhow::Result<()> {
    let group = query_one(
        analysis,
        "SELECT hash FROM clone_group WHERE engine = 'module-responsibility' AND is_entrypoint = 1 AND target_kind = 'bin'",
    )
    .context("entrypoint responsibility duplication should be surfaced")?;
    let members = query(
        analysis,
        &format!(
            "SELECT module_key FROM clone_instance WHERE engine = 'module-responsibility' AND hash = '{}'",
            group["hash"].as_str().context("clone hash")?
        ),
    )?;
    for module in ["main", "custom"] {
        assert!(
            members.contains(&serde_json::json!({"module_key": module})),
            "{module}"
        );
    }

    Ok(())
}

fn validate_entrypoint_review(fixture: &Path, config: &str, analysis: &Path) -> anyhow::Result<()> {
    let diff_file = fixture.join("entrypoint.diff");
    fs::write(
        &diff_file,
        "diff --git a/tools/custom.rs b/tools/custom.rs\n--- a/tools/custom.rs\n+++ b/tools/custom.rs\n@@ -1 +1 @@\n-old\n+new\n",
    )
    .context("entrypoint diff should be written")?;
    run(&[
        "review",
        "--diff-file",
        &diff_file.to_string_lossy(),
        "--config",
        config,
    ])?;
    let entrypoints = query(analysis, "SELECT * FROM review_entrypoint")?;
    assert!(entrypoints.iter().any(|entrypoint| {
        entrypoint["module_key"] == "custom"
            && entrypoint["target_kind"] == "bin"
            && entrypoint["entrypoint_kind"] == "bin"
    }));

    Ok(())
}

fn correctness_writes_review_and_test_catalog(root: &Path) -> anyhow::Result<()> {
    let run = query_one(root, "SELECT test_count FROM test_run")?;
    assert_eq!(run["test_count"], 0);
    assert!(query(root, "SELECT id FROM test_case")?.is_empty());

    Ok(())
}

fn correctness_attributes_inline_tests_to_production_modules(
    analysis: &Path,
) -> anyhow::Result<()> {
    let tests = query(analysis, "SELECT name, path, tested_modules FROM test_case")?;
    let tested = |test: &Value| -> Vec<String> {
        test["tested_modules"]
            .as_str()
            .unwrap_or_default()
            .split(',')
            .map(str::to_string)
            .collect()
    };
    let domain_test = tests
        .iter()
        .find(|test| test["name"] == "macro_case_test")
        .context("domain test should be discovered")?;
    assert!(tested(domain_test).contains(&"domain".to_string()));
    let integration_test = tests
        .iter()
        .find(|test| test["path"] == "tests/duplicate_a.rs")
        .context("integration test should be discovered")?;
    assert!(tested(integration_test).contains(&"alpha".to_string()));

    Ok(())
}

#[test]
fn check_command_enforces_threshold_policy() -> anyhow::Result<()> {
    let root = write_architecture_fixture("threshold-policy", true)?;
    let config_path = root.join("rqlens.toml");
    let config = config_path.to_str().context("fixture value")?;
    run(&["measure", "map", "--config", config])?;
    let check = run(&[
        "check",
        "--fail-on",
        "threshold",
        "--max-total-score",
        "10000",
        "--config",
        config,
    ])?;
    let report: Value = serde_json::from_slice(&check.stdout)?;
    assert_eq!(report["passed"], true);

    Ok(())
}

fn hotspots_report_syntax_fact_confidence(analysis: &Path) -> anyhow::Result<()> {
    let artifact = query_one(
        analysis,
        "SELECT complete, confidence_scope FROM artifact WHERE tool = 'hotspots'",
    )?;
    assert_eq!(artifact["complete"], 1);
    assert_eq!(artifact["confidence_scope"], "syntax_facts");
    let gaps = query(
        analysis,
        "SELECT kind, detail FROM artifact_gap WHERE tool = 'hotspots'",
    )?;
    assert_eq!(
        gaps,
        vec![
            serde_json::json!({"kind": "required", "detail": "rust_source_files"}),
            serde_json::json!({"kind": "required", "detail": "rust_syntax_facts"}),
        ]
    );

    Ok(())
}

#[test]
fn architecture_rules_report_violations_through_the_policy_gate() -> anyhow::Result<()> {
    let project = project::Project::library("layers", "pub mod domain;\npub mod service;\n")?;
    project
        .write("src/domain.rs", "use crate::service::run;\npub fn value() -> i32 { run() }\n")?
        .write("src/service.rs", "pub fn run() -> i32 { 1 }\n")?
        .config(
            "[[architecture.rules]]\nid = 'domain-is-pure'\nfrom = ['*::*::domain']\ndeny = ['*::*::service']\nlevel = 'error'\n",
        )?;
    project.run(&["measure", "architecture-rules"])?;
    let finding =
        project.row("SELECT rule_id, message FROM finding WHERE tool = 'architecture-rules'")?;
    assert_eq!(finding["rule_id"], "domain-is-pure");
    assert!(
        finding["message"]
            .as_str()
            .is_some_and(|text| text.contains("depends on"))
    );
    let check = project.rqlens(&["check"])?;
    assert!(!check.status.success());
    let report: Value = serde_json::from_slice(&check.stdout)?;
    assert!(
        report["failed_policies"]
            .to_string()
            .contains("architecture-rules")
    );
    // Reversing the dependency satisfies the rule.
    project
        .write("src/domain.rs", "pub fn value() -> i32 { 1 }\n")?
        .write(
            "src/service.rs",
            "pub fn run() -> i32 { crate::domain::value() }\n",
        )?;
    project.run(&["measure", "architecture-rules"])?;
    assert!(
        project
            .query("SELECT * FROM finding WHERE tool = 'architecture-rules'")?
            .is_empty()
    );
    Ok(())
}
