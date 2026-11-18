//! CLI trust regressions: compare evidence without sorting or deleting findings.
#[path = "support/evidence.rs"]
mod evidence;
#[path = "support/report.rs"]
mod report;
use anyhow::Context;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn fixture(source: &str) -> anyhow::Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = 'trust-fixture'\nversion = '0.0.0'\nedition = '2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = 'disabled'\n",
    )?;
    Ok(root)
}

fn invoke(root: &Path, args: &[&str]) -> anyhow::Result<Output> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .args([
            "--config",
            root.join("rqlens.toml").to_str().context("fixture value")?,
        ])
        .current_dir(root)
        .output()?;
    report::keep(&root.join("analysis"), args, &output.stdout);
    Ok(output)
}

fn measure(root: &Path, tool: &str, file: &str) -> anyhow::Result<Value> {
    let output = invoke(root, &["measure", tool])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let config = root.join("rqlens.toml");
    match tool {
        "type-health" => return evidence::document(&config, tool, "type_health"),
        "locality" => return evidence::document(&config, tool, "locality"),
        "map" => {
            let mut document = evidence::document(&config, tool, "map_node")?;
            document["edges"] = Value::Array(evidence::query(&config, "SELECT * FROM map_edge")?);
            return Ok(document);
        }
        "correctness" => {
            let mut document = evidence::document(&config, tool, "test_case")?;
            let summary =
                evidence::query(&config, "SELECT * FROM test_run WHERE tool = 'correctness'")?;
            document["data"]["summary"] = summary.into_iter().next().unwrap_or_default();
            return Ok(document);
        }
        _ => {}
    }
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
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
    let _output = invoke(root, &["check", "--fail-on", "partial"])?;
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("analysis/policy_report.json"))?)?;
    Ok(report["artifact_status"]["type-health"]["status"].clone())
}

fn compile_fixture(root: &Path) -> anyhow::Result<()> {
    let compiled = Command::new("cargo")
        .args(["test", "--offline", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .output()?;
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    Ok(())
}

#[test]
fn omitted_macro_types_and_impl_only_inputs_are_not_complete_empty_results() -> anyhow::Result<()> {
    for source in [
        "macro_rules! types { () => { pub struct Generated; } } types!();\n",
        "trait Marker {} impl Marker for Vec<()> {}\n",
    ] {
        let root = fixture(source)?;
        let document = measure(root.path(), "type-health", "type_health.json")?;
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
    fs::create_dir_all(root.path().join("generator/src"))?;
    fs::write(
        root.path().join("generator/Cargo.toml"),
        "[package]\nname = 'generator'\nversion = '0.1.0'\nedition = '2024'\n[lib]\nproc-macro = true\n",
    )?;
    fs::write(
        root.path().join("generator/src/lib.rs"),
        "#[proc_macro_attribute] pub fn emit_type(_: proc_macro::TokenStream, mut item: proc_macro::TokenStream) -> proc_macro::TokenStream { item.extend(\"pub struct Generated;\".parse::<proc_macro::TokenStream>().unwrap()); item }\n",
    )?;
    let manifest = root.path().join("Cargo.toml");
    let mut content = fs::read_to_string(&manifest)?;
    content.push_str("\n[dependencies]\ngenerator = { path = 'generator' }\n");
    fs::write(&manifest, content)?;
    compile_fixture(root.path())?;
    let document = measure(root.path(), "type-health", "type_health.json")?;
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
    fs::write(root.path().join("src/other.rs"), "pub fn go() {}\n")?;
    for mode in ["disabled", "auto"] {
        fs::write(
            root.path().join("rqlens.toml"),
            format!(
                "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = '{mode}'\nrust_analyzer = '/rqlens-missing-test-analyzer'\n"
            ),
        )?;
        let document = measure(root.path(), "locality", "locality_metrics.json")?;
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
    let config = root.path().join("rqlens.toml");
    let published = || -> anyhow::Result<Value> {
        Ok(serde_json::json!([
            evidence::query(&config, "SELECT * FROM locality")?,
            evidence::query(
                &config,
                "SELECT measured_at, input_digest, complete FROM artifact WHERE tool = 'locality'"
            )?,
        ]))
    };
    let previous = published()?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='required'\nrust_analyzer='/rqlens-missing-test-analyzer'\n",
    )?;
    assert!(
        !invoke(root.path(), &["measure", "locality"])?
            .status
            .success()
    );
    assert_eq!(
        published()?,
        previous,
        "failed required analysis must not replace published evidence"
    );
    Ok(())
}

#[test]
#[ignore = "requires an installed rust-analyzer; run explicitly for semantic integration"]
fn independent_cargo_projects_resolve_without_cross_project_guesses() -> anyhow::Result<()> {
    let root = fixture("mod other; pub fn call() { other::go(); }\n")?;
    fs::write(root.path().join("src/other.rs"), "pub fn go() {}\n")?;
    let independent = root.path().join("independent");
    fs::create_dir_all(independent.join("src"))?;
    fs::write(
        independent.join("Cargo.toml"),
        "[package]\nname='independent'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(
        independent.join("src/lib.rs"),
        "mod other; pub fn call() { other::go(); }\n",
    )?;
    fs::write(independent.join("src/other.rs"), "pub fn go() {}\n")?;
    compile_fixture(root.path())?;
    compile_fixture(&independent)?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src','independent/src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='required'\nidentity_timeout_seconds=30\n",
    )?;
    let first = measure(root.path(), "locality", "locality_metrics.json")?;
    assert_eq!(first["measurement_confidence"]["complete"], true);
    let callers = first["records"]
        .as_array()
        .context("records")?
        .iter()
        .filter(|row| row["outbound_dependencies"] == 1)
        .map(|row| row["package_name"].as_str().context("package"))
        .collect::<anyhow::Result<std::collections::BTreeSet<_>>>()?;
    assert_eq!(
        callers,
        ["independent", "trust-fixture"].into_iter().collect(),
        "{first:#}"
    );
    let second = measure(root.path(), "locality", "locality_metrics.json")?;
    assert_eq!(without_timestamps(first), without_timestamps(second));
    let config = root.path().join("rqlens.toml");
    let published = || -> anyhow::Result<Value> {
        Ok(serde_json::json!([
            evidence::query(&config, "SELECT * FROM locality")?,
            evidence::query(
                &config,
                "SELECT measured_at, input_digest, complete FROM artifact WHERE tool = 'locality'"
            )?,
        ]))
    };
    let previous = published()?;
    let manifest = independent.join("Cargo.toml");
    fs::write(
        &manifest,
        format!(
            "{}\n[dependencies]\nmissing={{path='absent'}}\n",
            fs::read_to_string(&manifest)?
        ),
    )?;
    assert!(
        !invoke(root.path(), &["measure", "locality"])?
            .status
            .success()
    );
    assert_eq!(
        published()?,
        previous,
        "unloadable projects must not publish or reuse complete evidence"
    );
    Ok(())
}

#[test]
fn virtual_workspace_correctness_is_repeatable_without_a_root_package() -> anyhow::Result<()> {
    let root = fixture("")?;
    fs::create_dir_all(root.path().join("member/src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers = ['member']\nresolver = '3'\n",
    )?;
    fs::write(
        root.path().join("member/Cargo.toml"),
        "[package]\nname = 'member'\nversion = '0.0.0'\nedition = '2024'\n",
    )?;
    fs::write(
        root.path().join("member/src/lib.rs"),
        "#[test] fn one() { assert_eq!(1, 1); }\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots = ['member/src']\noutput_dir = 'analysis'\n",
    )?;
    let first = without_timestamps(measure(
        root.path(),
        "correctness",
        "correctness_review.json",
    )?);
    assert_eq!(first["data"]["summary"]["test_count"], 1);
    assert_eq!(
        first,
        without_timestamps(measure(
            root.path(),
            "correctness",
            "correctness_review.json"
        )?)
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
        fs::write(
            root.path().join(format!("src/m{i}.rs")),
            "pub fn value() -> u8 { 1 }\n",
        )?;
    }
    let first = without_timestamps(measure(root.path(), "map", "map.json")?);
    let edges = first["edges"].as_array().context("fixture value")?;
    for kind in ["dependency", "containment"] {
        assert!(
            edges.iter().filter(|edge| edge["kind"] == kind).count() >= 12,
            "fixture must exercise unordered {kind} adjacency sets"
        );
    }
    for _ in 0..3 {
        assert_eq!(
            first,
            without_timestamps(measure(root.path(), "map", "map.json")?)
        );
    }
    fs::write(
        root.path().join("src/m0.rs"),
        "pub fn value() -> u8 { 2 }\npub struct Added;\n",
    )?;
    let changed = without_timestamps(measure(root.path(), "map", "map.json")?);
    assert_ne!(first["input_fingerprint"], changed["input_fingerprint"]);
    assert_ne!(first["records"], changed["records"]);

    Ok(())
}
