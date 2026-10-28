//! Independent semantic availability and compilation-context freshness contracts.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn fixture(source: &str, verification: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='semantic-contract'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[verification]\n{verification}\n"
        ),
    )?;
    let status = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root.path())
        .status()?;
    assert!(status.success());
    Ok(root)
}

fn run(root: &Path, args: &[&str], debug_assertions: &str, success: bool) -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", debug_assertions)
        .env_remove("RUSTC_BOOTSTRAP")
        .output()?;
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn document(root: &Path, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(name),
    )?)?)
}

fn debug_evaluation(root: &Path) -> Result<Value> {
    let report = document(root, "policy_report.json")?;
    Ok(report["policy_rule_evaluations"]
        .as_array()
        .context("evaluations")?
        .iter()
        .find(|row| row["rule_id"] == "rust.api.public-debug")
        .context("Debug evaluation")?
        .clone())
}

#[test]
fn cargo_profile_configuration_cannot_reuse_a_clean_api_certificate() -> Result<()> {
    let root = fixture(
        "//! Configuration-sensitive library.\n#[cfg(debug_assertions)]\npub struct MissingDebug;\n",
        "lint_profile='library-v1'\n[policy.rules.\"rust.api.public-debug\"]\nlevel='error'\nmax=0",
    )?;
    run(root.path(), &["verify"], "false", true)?;
    run(root.path(), &["check"], "false", true)?;
    assert_eq!(debug_evaluation(root.path())?["observed"], 0);
    run(root.path(), &["check"], "true", false)?;
    assert_eq!(debug_evaluation(root.path())?["status"], "incomplete");
    run(root.path(), &["verify"], "true", true)?;
    run(root.path(), &["check"], "true", false)?;
    let evaluated = debug_evaluation(root.path())?;
    assert_eq!(
        evaluated["observed_findings"], 1,
        "changed Cargo profile actually exposes the undebuggable API"
    );
    Ok(())
}

const COMPILED_API: &str = r#"//! Compiler-visible crate documentation.
mod implementation {
    /// Original definition documentation.
    #[derive(Debug)]
    pub struct Visible {
        /// Public field.
        pub value: u8,
        private: u8,
    }
    pub struct Unexported;
    pub trait Debug {}
    pub struct Lookalike;
    impl Debug for Lookalike {}
}
/// Separate export documentation.
pub use implementation::Visible as Alias;
pub use implementation::Lookalike;
macro_rules! generate { () => { /// Compiler-generated API.
pub struct Generated; }; }
generate!();
#[cfg(feature="extra")]
pub enum Extra { Variant { value: u8 } }
/// A public trait.
pub trait Contract { /// Inherited public visibility.
fn required(&self); }
"#;

fn capture(root: &Path) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["measure", "semantic-api", "--config"])
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(document(root, "semantic_api.json")?["data"].clone())
}

fn item<'a>(data: &'a Value, name: &str) -> Result<&'a Value> {
    data["items"]
        .as_array()
        .context("compiled items")?
        .iter()
        .find(|row| row["name"] == name)
        .with_context(|| format!("missing compiled item {name}: {data}"))
}

#[test]
fn actual_compilation_resolves_generated_exports_and_trait_identity() -> Result<()> {
    let root = fixture(COMPILED_API, "public_api_backend='rustdoc-json-v1'")?;
    let manifest = root.path().join("Cargo.toml");
    fs::write(
        &manifest,
        format!("{}\n[features]\nextra=[]\n", fs::read_to_string(&manifest)?),
    )?;
    let data = capture(root.path())?;
    assert_eq!(data["backend"], "rustdoc-json-v1");
    item(&data, "Generated")?;
    item(&data, "required")?;
    assert!(
        !data["items"]
            .as_array()
            .context("items")?
            .iter()
            .any(|row| row["name"] == "Unexported"
                || row["name"] == "private"
                || row["name"] == "Extra")
    );
    let visible = item(&data, "Visible")?;
    assert_eq!(
        visible["standard_debug"]["status"],
        "standard-debug-implementation-observed"
    );
    assert!(
        visible["export_paths"]
            .as_array()
            .context("export paths")?
            .iter()
            .any(|path| path
                .as_array()
                .is_some_and(|parts| parts.last() == Some(&Value::from("Alias"))))
    );
    assert_ne!(
        item(&data, "Lookalike")?["standard_debug"]["status"],
        "standard-debug-implementation-observed"
    );
    assert!(
        data["exports"]
            .as_array()
            .context("exports")?
            .iter()
            .any(|edge| edge["reexport_docs"]
                .as_str()
                .is_some_and(|docs| docs.contains("Separate export")))
    );
    let old_context = data["contexts"][0]["context_id"].clone();
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src']\noutput_dir='analysis'\n[verification]\npublic_api_backend='rustdoc-json-v1'\nfeatures=['extra']\n",
    )?;
    let changed = capture(root.path())?;
    item(&changed, "Extra")?;
    assert_ne!(changed["contexts"][0]["context_id"], old_context);
    Ok(())
}

#[test]
fn failed_rustdoc_cannot_reuse_a_successful_capture() -> Result<()> {
    let root = fixture(
        "//! Library.\npub struct PreviouslyCaptured;\n",
        "public_api_backend='rustdoc-json-v1'",
    )?;
    item(&capture(root.path())?, "PreviouslyCaptured")?;
    fs::write(root.path().join("src/lib.rs"), "this is not valid Rust\n")?;
    let failed = capture(root.path())?;
    assert!(
        failed["summary"]["item_count"].is_null(),
        "failed compilation cannot certify an inventory: {failed}"
    );
    assert!(
        failed["items"].as_array().context("items")?.is_empty(),
        "old capture leaked into a failed invocation"
    );
    Ok(())
}

#[test]
fn attached_public_trait_dependency_is_not_reported_as_no_public_dependencies() -> Result<()> {
    let root = fixture(
        "//! Library.\npub struct Public;\nimpl trait_provider::Operation for Public { fn operate(&self) -> bool { true } }\n",
        "public_api_backend='rustdoc-json-v1'",
    )?;
    fs::create_dir_all(root.path().join("dependency/src"))?;
    fs::write(
        root.path().join("dependency/Cargo.toml"),
        "[package]\nname='trait-provider'\nversion='0.0.0'\nedition='2024'\n",
    )?;
    fs::write(
        root.path().join("dependency/src/lib.rs"),
        "//! Trait dependency.\npub trait Operation { fn operate(&self) -> bool; }\n",
    )?;
    let manifest = root.path().join("Cargo.toml");
    fs::write(
        &manifest,
        format!(
            "{}exclude=['dependency']\n[dependencies]\ntrait-provider={{path='dependency'}}\n",
            fs::read_to_string(&manifest)?
        ),
    )?;
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root.path())
            .status()?
            .success()
    );
    let data = capture(root.path())?;
    let dependencies = data["contexts"][0]["inventory"]["public_dependencies"]
        .as_array()
        .context("public dependencies")?;
    assert!(
        dependencies.iter().any(
            |row| row["provenance"]["status"] == "cargo-artifact-path-match"
                && row["provenance"]["binding"]["package"]["name"] == "trait-provider"
        ),
        "public impl is a compiler-observed external API relationship, not an empty dependency set: {dependencies:?}"
    );
    Ok(())
}

#[test]
fn disabled_semantic_backend_is_not_a_measured_empty_api() -> Result<()> {
    let root = fixture("//! Library.\npub struct Visible;\n", "public_api=false")?;
    run(root.path(), &["measure", "semantic-api"], "true", true)?;
    let artifact = document(root.path(), "semantic_api.json")?;
    assert_eq!(artifact["data"]["summary"]["status"], "disabled");
    assert!(
        artifact["data"]["summary"]["item_count"].is_null(),
        "disabled observation is not an API inventory of zero: {artifact}"
    );
    Ok(())
}
