//! Consumer-facing regression contracts for authored documentation evidence.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, process::Command};

fn measure(source: &str, tool: &str, artifact: &str) -> Result<Value> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='doc-contract'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n",
    )?;
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["measure", tool, "--config"])
        .arg(root.path().join("rqlens.toml"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&fs::read(
        root.path().join("analysis").join(artifact),
    )?)?)
}

#[test]
fn public_member_denominator_and_hidden_items_are_observable() -> Result<()> {
    let document = measure(
        r#"#![doc = "Crate contract."]
/// A documented record.
pub struct Record {
    /// A public field.
    pub value: u8,
}
impl Record {
    /// Read the record value.
    pub fn value(&self) -> u8 { self.value }
}
/// A supported operation.
pub trait Operation {
    /// Perform the operation.
    fn perform(&self);
}
impl Operation for Record { fn perform(&self) {} }
/// A protocol outcome.
pub enum Outcome {
    /// Completed successfully.
    Done,
    /// Needs retry.
    Retry,
}
#[doc(hidden)]
pub fn internal() {}
#[doc = ""]
pub fn missing() {}
"#,
        "api-health",
        "api_health.json",
    )?;
    let row = document["records"]
        .as_array()
        .context("API rows")?
        .first()
        .context("crate API")?;
    assert_eq!(row["crate_level_documentation"], true);
    assert_eq!(row["public_item_count"], 9);
    assert_eq!(row["documented_public_item_count"], 8);
    assert_eq!(row["missing_documentation_count"], 1);
    Ok(())
}

#[test]
fn a_heading_inside_a_long_code_fence_is_not_a_safety_contract() -> Result<()> {
    let document = measure(
        "/// ````rust\n/// ```\n/// # Safety\n/// This is example text, not a contract.\n/// ````\npub unsafe fn unchecked() {}\n",
        "reliability",
        "reliability_findings.json",
    )?;
    assert!(
        document["records"]
            .as_array()
            .context("findings")?
            .iter()
            .any(|row| row["rule_id"] == "rust.safety.missing-safety-docs")
    );
    Ok(())
}

#[test]
fn public_unsafe_method_needs_a_section_not_a_keyword() -> Result<()> {
    let document = measure(
        r#"pub struct Record;
impl Record {
    /// This mentions safety but provides no contract.
    pub unsafe fn missing(&self) {}
    /// # Safety
    /// Caller must hold the external protocol lock.
    pub unsafe fn documented(&self) {}
}
"#,
        "reliability",
        "reliability_findings.json",
    )?;
    let rows = document["records"].as_array().context("reliability rows")?;
    let missing = rows
        .iter()
        .filter(|row| row["rule_id"] == "rust.safety.missing-safety-docs")
        .collect::<Vec<_>>();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["line"], 4);
    Ok(())
}

#[test]
fn a_hidden_root_type_does_not_hide_a_shadowing_modules_public_methods() -> Result<()> {
    let document = measure(
        "#[doc(hidden)]\npub struct Record;\n/// A public namespace.\npub mod nested {\n    /// An unrelated visible type.\n    pub struct Record;\n    impl Record { pub fn undocumented(&self) {} }\n}\n",
        "api-health",
        "api_health.json",
    )?;
    assert_eq!(document["records"][0]["public_item_count"], 3);
    assert_eq!(document["records"][0]["missing_documentation_count"], 1);
    Ok(())
}

#[test]
fn custom_attributes_leave_generated_documentation_scope_unknown() -> Result<()> {
    let document = measure(
        "#[generated_api]\npub struct Record;\n",
        "api-health",
        "api_health.json",
    )?;
    assert_eq!(document["measurement_confidence"]["partial"], true);
    Ok(())
}

#[test]
fn exported_macro_definitions_are_part_of_the_authored_api() -> Result<()> {
    let document = measure(
        "/// Emit a protocol value.\n#[macro_export]\nmacro_rules! value { () => { 1u8 }; }\n",
        "api-health",
        "api_health.json",
    )?;
    let row = &document["records"][0];
    assert_eq!(row["public_item_count"], 1);
    assert_eq!(row["documented_public_item_count"], 1);
    Ok(())
}

#[test]
fn unknown_documentation_does_not_make_known_source_metrics_unknown() -> Result<()> {
    let source =
        "#[doc = include_str!(\"guide.md\")]\npub fn identity(value: u8) -> u8 { value }\n";
    let api = measure(source, "api-health", "api_health.json")?;
    assert_eq!(api["measurement_confidence"]["partial"], true);
    let hotspots = measure(source, "hotspots", "hotspots.json")?;
    assert_eq!(hotspots["measurement_confidence"]["complete"], true);
    Ok(())
}

#[test]
fn expression_macro_generated_api_is_not_a_complete_documentation_inventory() -> Result<()> {
    let document = measure(
        "pub struct Record;\nmacro_rules! extend { () => {{ impl Record { pub fn generated() {} } }}; }\nfn setup() { extend!(); }\n",
        "api-health",
        "api_health.json",
    )?;
    assert_eq!(document["measurement_confidence"]["partial"], true);
    Ok(())
}

#[test]
fn long_comment_is_valid_but_a_string_literal_is_not_a_rationale() -> Result<()> {
    let document = measure(
        r#"fn documented(pointer: *const u8) -> u8 {
    // SAFETY: caller owns a live initialized byte.
    // The allocation remains live for this call.
    // No concurrent writer exists.
    // The pointer is aligned and nonnull.
    unsafe { *pointer }
}
fn undocumented(pointer: *const u8) -> u8 {
    let _text = "SAFETY: not a comment";
    unsafe { *pointer }
}
"#,
        "reliability",
        "reliability_findings.json",
    )?;
    let rows = document["records"].as_array().context("reliability rows")?;
    let missing = rows
        .iter()
        .filter(|row| row["rule_id"] == "rust.safety.undocumented-unsafe")
        .collect::<Vec<_>>();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["line"], 10);
    Ok(())
}
