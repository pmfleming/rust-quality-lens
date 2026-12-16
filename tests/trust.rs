//! CLI trust regressions: compare evidence without sorting or deleting findings.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/fake.rs"]
pub mod fake;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::Context;
use project::Project;
use serde_json::Value;
use std::path::Path;

fn fixture(source: &str) -> anyhow::Result<Project> {
    let root = Project::library("trust-fixture", source)?;
    root.write("rqlens.toml", "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = 'disabled'\n")?;
    Ok(root)
}

/// Measures `tool` again even on unchanged inputs: these tests compare
/// independent productions, not reused evidence.
fn measure(root: &Path, tool: &str) -> anyhow::Result<Value> {
    project::expect(
        &mut project::command(root, &["measure", tool, "--no-reuse"]),
        true,
    )?;
    let config = root.join("rqlens.toml");
    let table = match tool {
        "map" => "map_node",
        "correctness" => "test_case",
        "type-health" => "type_health",
        other => other,
    };
    let mut document = evidence::document(&config, tool, table)?;
    if tool == "map" {
        document["edges"] = Value::Array(evidence::query(&config, "SELECT * FROM map_edge")?);
    } else if tool == "correctness" {
        let summary = evidence::tool_rows(&config, "test_run", tool)?;
        document["data"]["summary"] = summary.into_iter().next().unwrap_or_default();
    }
    Ok(document)
}

fn without_timestamps(mut value: Value) -> Value {
    match &mut value {
        Value::Object(fields) => {
            fields.remove("generated_at");
            fields.remove("measured_at");
            for item in fields.values_mut() {
                *item = without_timestamps(item.take());
            }
        }
        Value::Array(items) => {
            for item in items {
                *item = without_timestamps(item.take());
            }
        }
        _ => {}
    }
    value
}

fn type_policy_status(root: &Path) -> anyhow::Result<Value> {
    let output = project::command(root, &["check", "--fail-on", "partial"]).output()?;
    Ok(report::policy(&output)?["artifact_status"]["type-health"]["status"].clone())
}

fn compile_fixture(root: &Path) -> anyhow::Result<()> {
    let mut test = std::process::Command::new("cargo");
    test.args(["test", "--offline", "--manifest-path"])
        .arg(root.join("Cargo.toml"));
    project::expect(&mut test, true)?;
    Ok(())
}

#[test]
fn omitted_macro_types_and_impl_only_inputs_are_not_complete_empty_results() -> anyhow::Result<()> {
    for source in [
        "macro_rules! types { () => { pub struct Generated; } } types!();\n",
        "trait Marker {} impl Marker for Vec<()> {}\n",
    ] {
        let root = fixture(source)?;
        let document = measure(root.path(), "type-health")?;
        assert_eq!(document["records"], serde_json::json!([]));
        assert_eq!(document["measurement_confidence"]["complete"], false);
        assert!(
            !document["measurement_confidence"]["unsupported_pattern"]
                .as_array()
                .context("fixture value")?
                .is_empty()
        );
        assert_eq!(type_policy_status(root.path())?, "partial");
    }
    Ok(())
}

#[test]
fn compiling_attribute_generated_types_are_explicitly_unexpanded() -> anyhow::Result<()> {
    let root = fixture(
        "#[generator::emit_type] pub struct Authored;\n#[test] fn generated_exists() { let _ = Generated; }\n",
    )?;
    root.write("generator/Cargo.toml", "[package]\nname = 'generator'\nversion = '0.1.0'\nedition = '2024'\n[lib]\nproc-macro = true\n")?;
    root.write("generator/src/lib.rs", "#[proc_macro_attribute] pub fn emit_type(_: proc_macro::TokenStream, mut item: proc_macro::TokenStream) -> proc_macro::TokenStream { item.extend(\"pub struct Generated;\".parse::<proc_macro::TokenStream>().unwrap()); item }\n")?;
    root.append(
        "Cargo.toml",
        "\n[dependencies]\ngenerator = { path = 'generator' }\n",
    )?;
    compile_fixture(root.path())?;
    let document = measure(root.path(), "type-health")?;
    assert_eq!(document["measurement_confidence"]["complete"], false);
    assert!(
        document["measurement_confidence"]["unsupported_pattern"]
            .as_array()
            .context("fixture value")?
            .iter()
            .any(|reason| reason
                .as_str()
                .unwrap_or_default()
                .contains("#[generator::emit_type]"))
    );
    assert_eq!(
        document["records"]
            .as_array()
            .context("fixture value")?
            .len(),
        1
    );
    assert_eq!(document["records"][0]["type_name"], "Authored");
    assert!(document["records"][0]["method_count"].is_null());
    assert_eq!(type_policy_status(root.path())?, "partial");

    Ok(())
}

#[test]
fn requested_but_disabled_or_missing_semantics_are_partial() -> anyhow::Result<()> {
    let root = fixture("pub mod other; pub fn call() { other::go(); }\n")?;
    root.write("src/other.rs", "pub fn go() {}\n")?;
    for mode in ["disabled", "auto"] {
        root.write("rqlens.toml", &format!(
                "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = '{mode}'\nrust_analyzer = '/rqlens-missing-test-analyzer'\n"
            ))?;
        let document = measure(root.path(), "locality")?;
        assert_eq!(document["measurement_confidence"]["complete"], false);
        assert_eq!(
            document["measurement_confidence"]["semantic_identity"]["complete"],
            0
        );
        assert!(
            document["measurement_confidence"]["missing_input"]
                .as_array()
                .context("fixture value")?
                .iter()
                .any(|reason| reason.as_str().unwrap_or_default().contains("semantic"))
        );
    }
    let previous = published_locality(root.path())?;
    root.write("rqlens.toml", "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='required'\nrust_analyzer='/rqlens-missing-test-analyzer'\n")?;
    assert_locality_kept(
        root.path(),
        &previous,
        "failed required analysis must not replace published evidence",
    )?;
    Ok(())
}

#[test]
#[ignore = "requires an installed rust-analyzer; run explicitly for semantic integration"]
fn independent_cargo_projects_resolve_without_cross_project_guesses() -> anyhow::Result<()> {
    let root = fixture("mod other; pub fn call() { other::go(); }\n")?;
    nested_independent_project(&root)?;
    root.write("rqlens.toml", "source_roots=['src','independent/src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='required'\nidentity_timeout_seconds=30\n")?;
    let first = measure(root.path(), "locality")?;
    assert_eq!(first["measurement_confidence"]["complete"], true);
    let callers = first["records"]
        .as_array()
        .context("records")?
        .iter()
        .filter(|row| row["outbound_dependencies"] == 1)
        .filter_map(|row| row["package_name"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        callers,
        ["independent", "trust-fixture"].into_iter().collect(),
        "{first:#}"
    );
    let second = measure(root.path(), "locality")?;
    assert_eq!(without_timestamps(first), without_timestamps(second));
    let previous = published_locality(root.path())?;
    root.append(
        "independent/Cargo.toml",
        "\n[dependencies]\nmissing={path='absent'}\n",
    )?;
    assert_locality_kept(
        root.path(),
        &previous,
        "unloadable projects must not publish or reuse complete evidence",
    )
}

/// A second, independent Cargo project inside `root` with the same module
/// layout as the fixture: `call` in the crate root uses `other::go`. Both
/// are compiled.
fn nested_independent_project(root: &Project) -> anyhow::Result<()> {
    root.write(
        "independent/Cargo.toml",
        "[package]\nname='independent'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
    )?;
    for directory in ["", "independent/"] {
        root.write(&format!("{directory}src/other.rs"), "pub fn go() {}\n")?;
    }
    root.write(
        "independent/src/lib.rs",
        "mod other; pub fn call() { other::go(); }\n",
    )?;
    compile_fixture(root.path())?;
    compile_fixture(&root.join("independent"))
}

#[test]
fn virtual_workspace_correctness_is_repeatable_without_a_root_package() -> anyhow::Result<()> {
    let root = fixture("")?;
    root.write(
        "Cargo.toml",
        "[workspace]\nmembers = ['member']\nresolver = '3'\n",
    )?;
    root.write(
        "member/Cargo.toml",
        "[package]\nname = 'member'\nversion = '0.0.0'\nedition = '2024'\n",
    )?;
    root.write(
        "member/src/lib.rs",
        "#[test] fn one() { assert_eq!(1, 1); }\n",
    )?;
    root.write(
        "rqlens.toml",
        "source_roots = ['member/src']\noutput_dir = 'analysis'\n",
    )?;
    let first = without_timestamps(measure(root.path(), "correctness")?);
    assert_eq!(first["data"]["summary"]["test_count"], 1);
    assert_eq!(
        first,
        without_timestamps(measure(root.path(), "correctness")?)
    );

    Ok(())
}

#[test]
fn repeated_map_preserves_edge_order_and_evidence() -> anyhow::Result<()> {
    let declarations = (0..12)
        .map(|i| format!("pub mod m{i};\n"))
        .collect::<String>();
    let calls = (0..12)
        .map(|i| format!("m{i}::value();\n"))
        .collect::<String>();
    let root = fixture(&format!("{declarations}pub fn call() {{ {calls} }}\n"))?;
    for i in 0..12 {
        root.write(&format!("src/m{i}.rs"), "pub fn value() -> u8 { 1 }\n")?;
    }
    let first = without_timestamps(measure(root.path(), "map")?);
    let edges = first["edges"].as_array().context("fixture value")?;
    for kind in ["dependency", "containment"] {
        assert!(
            edges.iter().filter(|edge| edge["kind"] == kind).count() >= 12,
            "fixture must exercise unordered {kind} adjacency sets"
        );
    }
    for _ in 0..3 {
        assert_eq!(first, without_timestamps(measure(root.path(), "map")?));
    }
    root.write(
        "src/m0.rs",
        "pub fn value() -> u8 { 2 }\npub struct Added;\n",
    )?;
    let changed = without_timestamps(measure(root.path(), "map")?);
    assert_ne!(first["input_fingerprint"], changed["input_fingerprint"]);
    assert_ne!(first["records"], changed["records"]);

    Ok(())
}

/// Locality rows and their artifact provenance as published.
fn published_locality(root: &Path) -> anyhow::Result<Value> {
    let config = root.join("rqlens.toml");
    Ok(serde_json::json!([
        evidence::query(&config, "SELECT * FROM locality")?,
        evidence::query(
            &config,
            "SELECT measured_at, input_digest, complete FROM artifact WHERE tool = 'locality'"
        )?,
    ]))
}

/// A failed `measure locality` leaves the `previous` evidence in place.
fn assert_locality_kept(root: &Path, previous: &Value, why: &str) -> anyhow::Result<()> {
    project::expect(&mut project::command(root, &["measure", "locality"]), false)?;
    assert_eq!(&published_locality(root)?, previous, "{why}");
    Ok(())
}

/// A probe that answers late, as on a busy machine, still labels and
/// enables evidence: Git history and the analyzer's version wait as long as
/// the commands they stand for, not a few seconds.
#[test]
fn late_probes_still_label_and_enable_evidence() -> anyhow::Result<()> {
    let root = fixture("pub mod other; pub fn call() { other::go(); }\n")?;
    root.write("src/other.rs", "pub fn go() {}\n")?;
    root.write("rqlens.toml", "[rust]\nidentity_resolution = 'auto'\n")?;
    root.commit_all("fixture")?;
    let history = tempfile::tempdir()?;
    let slow = "git rev-parse --is-inside-work-tree;rust-analyzer --version";
    fake::faked(
        &root,
        &history.path().join("runs.db"),
        &["measure", "map", "--no-reuse"],
        fake::NO_TRIGGER,
        &[("FAKE_SLOW", slow)],
    )?
    .succeeded()?;
    let config = root.config_path();
    let input = |sql: &str| -> anyhow::Result<Value> {
        let rows = evidence::query(&config, sql)?;
        rows.into_iter().next().context("no row")
    };
    let git = input("SELECT status FROM map_input WHERE name = 'git_history'")?;
    assert_eq!(git["status"], "available");
    let analyzer = input(
        "SELECT text FROM artifact_input \
         WHERE tool = 'map' AND name = 'semantic_identity.analyzer_version'",
    )?;
    assert_eq!(analyzer["text"], "rust-analyzer 0.0.0-fake");
    Ok(())
}
