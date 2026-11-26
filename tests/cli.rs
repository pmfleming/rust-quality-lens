#[path = "support/project.rs"]
mod project;
use anyhow::Context;

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rqlens() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rqlens"))
}

fn run(args: &[&str]) -> anyhow::Result<std::process::Output> {
    let output = Command::new(rqlens())
        .env("RQLENS_RUNS_DB", "off")
        .args(args)
        .current_dir(repo_root())
        .output()
        .context("rqlens command should run")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

// All CLI fixtures use the same analysis layout; keep invocation and lookup together.
fn measure_fixture(tool: &str, config: &str) -> anyhow::Result<PathBuf> {
    run(&["measure", tool, "--config", config])?;
    Ok(repo_root()
        .join(config)
        .parent()
        .context("fixture config has a parent")?
        .join("target/analysis"))
}

fn json_array(value: &Value) -> anyhow::Result<&Vec<Value>> {
    value.as_array().context("expected a JSON array")
}

fn read_document(path: impl AsRef<Path>) -> anyhow::Result<Value> {
    serde_json::from_str(&fs::read_to_string(path).context("json file should exist")?)
        .context("json should parse")
}

/// Rows from the evidence database in `analysis`, through the public CLI.
fn query(analysis: &Path, sql: &str) -> anyhow::Result<Vec<Value>> {
    let output = run(&[
        "query",
        "--output-dir",
        analysis.to_str().context("analysis path")?,
        sql,
    ])?;
    serde_json::from_slice(&output.stdout).context("query rows should parse")
}

fn query_one(analysis: &Path, sql: &str) -> anyhow::Result<Value> {
    query(analysis, sql)?
        .into_iter()
        .next()
        .with_context(|| format!("no rows for {sql}"))
}

fn fixture_root(name: &str) -> anyhow::Result<PathBuf> {
    let root = repo_root().join("target/test-fixtures").join(name);
    if root.exists() {
        fs::remove_dir_all(&root).context("old test fixture should be removable")?;
    }
    fs::create_dir_all(root.join("src")).context("test fixture src should be created")?;
    Ok(root)
}

fn write_files(root: &Path, files: &[(&str, &str)]) -> anyhow::Result<()> {
    files
        .iter()
        .try_for_each(|(path, text)| {
            let path = root.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, text)
        })
        .context("fixture files should be written")?;

    Ok(())
}

fn write_clone_fixture(name: &str) -> anyhow::Result<PathBuf> {
    let root = fixture_root(name)?;
    fs::create_dir_all(root.join("tests")).context("test fixture tests should be created")?;
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "clone-confidence"
version = "0.1.0"
edition = "2024"
"#,
    )
    .context("test manifest should be written")?;
    fs::write(
        root.join("rqlens.toml"),
        r#"project_name = "clone-confidence"
project_root = "."
source_roots = ["src"]
output_dir = "target/analysis"
"#,
    )
    .context("test config should be written")?;
    let repeated = |name| {
        format!(
            r#"pub fn repeated_{name}(input: usize) -> usize {{
    let first = input + 1;
    let second = first + 2;
    let third = second + 3;
    let fourth = third + 4;
    if fourth > 10 {{
        fourth
    }} else {{
        input
    }}
}}
"#
        )
    };
    fs::write(
        root.join("src/lib.rs"),
        format!(
            "\npub mod alpha;\npub mod beta;\n\n{}\n{}",
            repeated("one"),
            repeated("two")
        ),
    )?;
    for (module, increment, threshold) in [("alpha", 1, 10), ("beta", 5, 30)] {
        let read = clone_function(&format!("read_{module}"), increment, threshold);
        let write = clone_function(&format!("write_{module}"), increment + 2, threshold + 10);
        fs::write(
            root.join(format!("src/{module}.rs")),
            format!("\n{read}\n{write}"),
        )?;
    }
    let duplicated_test = |threshold: usize| {
        format!(
            r#"
#[test]
fn duplicated_setup() {{
    let input = {threshold};
    let first = input + 1;
    let second = first + 2;
    let third = second + 3;
    assert!(third > input);
}}
"#
        )
    };
    fs::write(root.join("tests").join("dup_a.rs"), duplicated_test(10))
        .context("first duplicated test should be written")?;
    fs::write(root.join("tests").join("dup_b.rs"), duplicated_test(20))
        .context("second duplicated test should be written")?;
    Ok(root)
}

fn clone_function(name: &str, increment: usize, threshold: usize) -> String {
    let second = increment + 1;
    format!(
        r#"pub fn {name}(input: usize) -> usize {{
    let first = input + {increment};
    let second = first + {second};
    if second > {threshold} {{
        second
    }} else {{
        input
    }}
}}
"#
    )
}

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

fn write_syntax_error_fixture(name: &str) -> anyhow::Result<PathBuf> {
    let root = fixture_root(name)?;
    write_files(
        &root,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"syntax-error-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "rqlens.toml",
                "project_name = \"syntax-error-fixture\"\nproject_root = \".\"\nsource_roots = [\"src\"]\noutput_dir = \"target/analysis\"\n",
            ),
            (
                "src/lib.rs",
                "//! Partially measurable crate.\n\npub fn recovered(flag: bool) -> bool {\n    if flag { true } else { false }\n}\n\npub fn broken( {\n    // source metrics survive\n",
            ),
        ],
    )?;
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
    let output = run(&[
        "catalog",
        "--config",
        "tests/fixtures/mini_rust_project/rqlens.toml",
    ])?;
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
    // A private copy: review rows share tables with the fixture's evidence.
    let project = tempfile::tempdir()?;
    fs::create_dir(project.path().join("src"))?;
    for file in ["Cargo.toml", "rqlens.toml", "src/lib.rs", "src/math.rs"] {
        fs::copy(
            repo_root()
                .join("tests/fixtures/mini_rust_project")
                .join(file),
            project.path().join(file),
        )?;
    }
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
    let analysis = measure_fixture("all", "tests/fixtures/mini_rust_project/rqlens.toml")?;
    generated_artifacts_keep_expected_top_level_shapes(&analysis)?;
    generated_artifacts_match_envelope_conformance_snapshot(&analysis)?;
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
    correctness_writes_review_and_test_catalog(&analysis)?;
    hotspots_report_syntax_fact_confidence(&analysis)?;

    Ok(())
}

fn generated_artifacts_keep_expected_top_level_shapes(analysis: &Path) -> anyhow::Result<()> {
    let function = query_one(
        analysis,
        "SELECT * FROM function_hotspot WHERE tool = 'hotspots' LIMIT 1",
    )?;
    for key in ["module_key", "qualified_name", "score", "risk_level"] {
        assert!(function.get(key).is_some(), "missing function column {key}");
    }
    assert!(function["cyclomatic_complexity"].as_u64().is_some());
    assert!(function["cognitive_complexity"].as_u64().is_some());
    let module = query_one(
        analysis,
        "SELECT * FROM module_hotspot WHERE tool = 'hotspots' LIMIT 1",
    )?;
    assert!(module["cyclomatic_sum"].as_u64().is_some());
    assert!(module["cognitive_sum"].as_u64().is_some());
    for (kind, subject) in [
        ("function", &function["qualified_name"]),
        ("module", &module["path"]),
    ] {
        let components = query(
            analysis,
            &format!(
                "SELECT signal FROM score_component WHERE tool = 'hotspots' AND kind = '{kind}' AND subject = {subject}"
            ),
        )?;
        assert_eq!(components.len(), 4, "{kind} score components");
        let halstead = query_one(
            analysis,
            &format!(
                "SELECT total_operators, effort FROM halstead WHERE tool = 'hotspots' AND kind = '{kind}' AND subject = {subject}"
            ),
        )?;
        assert!(halstead["total_operators"].as_u64().is_some());
    }
    let run = query_one(analysis, "SELECT * FROM test_run")?;
    for key in ["test_count", "layer_ruleset", "run_status"] {
        assert!(run.get(key).is_some(), "missing test_run column {key}");
    }
    for table in ["map_node", "map_edge", "map_input"] {
        assert!(
            !query(analysis, &format!("SELECT * FROM {table}"))?.is_empty(),
            "{table}"
        );
    }

    Ok(())
}

fn generated_artifacts_match_envelope_conformance_snapshot(analysis: &Path) -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(include_str!("snapshots/artifact_envelopes.json"))
        .context("snapshot should parse")?;
    for (file, expected_keys) in expected.as_object().context("fixture value")? {
        let document = read_document(analysis.join(file))?;
        // Public schemas allow additive fields. Preserve required contract
        // fields without inventing a backwards-compatibility ban on extensions.
        let actual = document.as_object().context("artifact envelope")?;
        for key in json_array(expected_keys)? {
            let key = key.as_str().context("schema key")?;
            assert!(
                actual.contains_key(key),
                "missing contract field {file}:{key}"
            );
        }
        assert_eq!(document["schema_version"], 3);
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
    let config = "tests/fixtures/golden_rust_project/rqlens.toml";
    let analysis = measure_fixture("type-health", config)?;
    measure_fixture("correctness", config)?;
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
        "SELECT status FROM map_input WHERE name = 'hotspots.json'",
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
        "SELECT status FROM map_input WHERE name = 'hotspots.json'",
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

#[test]
fn telemetry_command_preserves_observed_operational_evidence() -> anyhow::Result<()> {
    // A private project: never write the repository's own evidence store.
    let project = tempfile::tempdir()?;
    fs::create_dir(project.path().join("src"))?;
    fs::write(project.path().join("src/lib.rs"), "pub fn value() {}\n")?;
    fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = 'telemetry-fixture'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n",
    )?;
    let config = project.path().join("rqlens.toml");
    fs::write(&config, "[rust]\nidentity_resolution = 'disabled'\n")?;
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
fn halstead_counts_survive_the_helper_and_artifact_pipeline() -> anyhow::Result<()> {
    let root = fixture_root("halstead")?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"halstead\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    )?;
    fs::write(
        root.join("rqlens.toml"),
        "project_name = \"halstead\"\nsource_roots = [\"src\"]\n[rust]\nidentity_resolution = \"disabled\"\n",
    )?;
    let source = "fn f(x: i32) -> i32 { x + x + 1 }";
    fs::write(root.join("src/lib.rs"), source)?;
    fs::write(root.join("src/empty.rs"), "// no tokens")?;
    let config = root.join("rqlens.toml");
    let config = config.to_str().context("fixture value")?;
    let expected = serde_json::json!({
        "distinct_operators": 6, "total_operators": 7,
        "distinct_operands": 4, "total_operands": 7,
        "vocabulary": 10, "length": 14,
        "volume": 14.0 * 10_f64.log2(), "difficulty": 5.25,
        "effort": 5.25 * (14.0 * 10_f64.log2()),
    });
    for text in [
        source,
        "/// ignored\n#[inline]\nfn f ( x: i32 ) -> i32 {\n // ignored +\n x + x + 1\n}",
    ] {
        fs::write(root.join("src/lib.rs"), text)?;
        run(&["measure", "hotspots", "--config", config])?;
        validate_halstead_report(&root, &expected)?;
    }
    Ok(())
}

fn validate_halstead_report(root: &Path, expected: &Value) -> anyhow::Result<()> {
    let analysis = root.join("target/analysis");
    let rows = query(
        &analysis,
        "SELECT kind, path, distinct_operators, total_operators, distinct_operands, total_operands, vocabulary, length, volume, difficulty, effort FROM halstead",
    )?;
    let nonempty = rows
        .iter()
        .filter(|row| {
            !row["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with("empty.rs")
        })
        .collect::<Vec<_>>();
    assert_eq!(nonempty.len(), 2);
    for row in nonempty {
        let mut counts = row.clone();
        if let Some(object) = counts.as_object_mut() {
            object.remove("kind");
            object.remove("path");
        }
        assert_eq!(&counts, expected);
    }
    let empty = rows
        .iter()
        .find(|row| {
            row["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with("empty.rs")
        })
        .context("empty module halstead")?;
    assert_eq!(empty["kind"], "module");
    assert_eq!(empty["length"], 0);
    assert_eq!(empty["effort"], 0.0);
    Ok(())
}

#[test]
fn clones_report_every_engine_with_source_scan_completeness() -> anyhow::Result<()> {
    let fixture = write_clone_fixture("clone-confidence")?;
    let config = fixture.join("rqlens.toml").to_string_lossy().to_string();
    run(&["measure", "clones", "--config", &config])?;
    let analysis = fixture.join("target/analysis");
    let artifact = query_one(
        &analysis,
        "SELECT complete FROM artifact WHERE tool = 'clones'",
    )?;
    assert_eq!(artifact["complete"], 1);
    let engines = query(
        &analysis,
        "SELECT DISTINCT engine FROM clone_group ORDER BY engine",
    )?;
    for engine in ["ast", "module-responsibility", "test-ast", "token"] {
        assert!(
            engines.contains(&serde_json::json!({"engine": engine})),
            "{engine}: {engines:?}"
        );
    }
    let responsibility = query(
        &analysis,
        "SELECT g.hash, i.module_key FROM clone_group g JOIN clone_instance i ON i.hash = g.hash AND i.engine = g.engine WHERE g.engine = 'module-responsibility'",
    )?;
    for module in ["alpha", "beta"] {
        assert!(
            responsibility.iter().any(|row| row["module_key"] == module),
            "{module}: {responsibility:?}"
        );
    }
    let summary = query_one(&analysis, "SELECT * FROM clone_summary")?;
    assert!(summary["duplication_percent"].as_f64().is_some());
    assert!(
        summary["source_nonblank_line_count"]
            .as_u64()
            .is_some_and(|lines| lines > 0)
    );

    Ok(())
}
#[test]
fn syntax_failures_preserve_partial_source_evidence() -> anyhow::Result<()> {
    let fixture = write_syntax_error_fixture("partial-syntax-evidence")?;
    let config = fixture.join("rqlens.toml").to_string_lossy().to_string();
    run(&["measure", "hotspots", "--config", &config])?;
    let analysis = fixture.join("target/analysis");

    let row = query_one(&analysis, "SELECT * FROM module_hotspot")?;
    assert_eq!(row["syntax_backend"], "tree-sitter-rust");
    assert!(
        row["parse_status"]
            .as_str()
            .context("fixture value")?
            .starts_with("parse_error:")
    );
    assert_eq!(row["sloc"], 4);
    assert_eq!(row["cloc"], 2);
    assert!(row["score"].is_null());
    assert_eq!(row["risk_level"], "unknown");
    assert!(row["cyclomatic_sum"].as_u64().is_some());
    let function = query_one(
        &analysis,
        "SELECT * FROM function_hotspot WHERE function_name = 'recovered'",
    )?;
    assert_eq!(function["syntax_backend"], "tree-sitter-rust");
    assert_eq!(function["cyclomatic_complexity"], 2);
    assert_eq!(function["cognitive_complexity"], 2);
    assert!(function["score"].is_null());
    // Recovered syntax never yields Halstead counts or score components.
    assert!(query(&analysis, "SELECT * FROM halstead")?.is_empty());
    assert!(query(&analysis, "SELECT * FROM score_component")?.is_empty());
    let observed = query(
        &analysis,
        "SELECT name, count FROM artifact_input WHERE tool = 'hotspots'",
    )?;
    for (name, count) in [
        ("rust_syntax_fact_files", 0),
        ("partial_source_metric_files", 1),
        ("tree_sitter_fallback_files", 1),
    ] {
        assert!(
            observed.contains(&serde_json::json!({"name": name, "count": count})),
            "{name}: {observed:?}"
        );
    }
    assert_eq!(
        query_one(
            &analysis,
            "SELECT complete FROM artifact WHERE tool = 'hotspots'"
        )?["complete"],
        0
    );

    Ok(())
}

#[test]
fn a_nested_run_cannot_wait_on_the_store_its_parent_is_writing() -> anyhow::Result<()> {
    // The measured project's tests may run rqlens on the same store while the
    // parent measurement holds the write lock: fail at once, never hang.
    let project = tempfile::tempdir()?;
    fs::create_dir(project.path().join("src"))?;
    fs::write(project.path().join("src/lib.rs"), "pub fn value() {}\n")?;
    fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname = 'nested'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n",
    )?;
    let config = project.path().join("rqlens.toml");
    fs::write(&config, "[rust]\nidentity_resolution = 'disabled'\n")?;
    let store = project.path().join("target/analysis/lens.db");
    let started = std::time::Instant::now();
    let output = Command::new(rqlens())
        .env("RQLENS_RUNS_DB", "off")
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
