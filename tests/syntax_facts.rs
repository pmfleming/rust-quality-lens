//! Syntax facts through the real CLI: Halstead counts, every clone engine,
//! and partial evidence when files do not parse.
#[path = "support/cli.rs"]
pub mod cli;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Context;
use cli::{fixture_root, query, query_one, run, write_files};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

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
