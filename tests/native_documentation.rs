//! End-to-end authored documentation/safety evidence and abstention regressions.
use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;

fn fixture(files: &[(&str, &str)]) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = 'native-docs-fixture'\nversion = '0.0.0'\nedition = '2024'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = 'disabled'\n",
    )?;
    for (file, content) in files {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().context("fixture parent")?)?;
        fs::write(path, content)?;
    }
    Ok(root)
}

fn measure(root: &Path, tool: &str, file: &str) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["measure", tool, "--config"])
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
}

#[test]
fn original_empty_hidden_and_inherent_method_probes_count_honestly() -> Result<()> {
    let root = fixture(&[(
        "src/lib.rs",
        r#"
#![doc = "Crate contract."]
#[doc = ""] pub struct Empty;
#[doc(hidden)] pub struct Hidden { pub field: u8 }
impl Hidden { pub fn hidden_method() {} }
impl Empty { pub fn undocumented_method() {} }
/// Documented enum.
pub enum Choice { /// Variant contract.
    Named { /// Payload contract.
        value: u8 },
    Tuple(#[doc = "Payload contract."] u8),
}
/// Trait contract.
pub trait Service { fn undocumented_method(); }
impl Service for Empty { fn undocumented_method() {} }
"#,
    )])?;
    let report = measure(root.path(), "api-health", "api_health.json")?;
    let rows = report["records"].as_array().context("API rows")?;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["public_item_count"], 9);
    assert_eq!(row["documented_public_item_count"], 5);
    assert_eq!(row["missing_documentation_count"], 4);
    assert_eq!(row["crate_level_documentation"], true);
    assert_eq!(
        row["visibility_scope"],
        "syntactic_pub_excluding_doc_hidden"
    );
    assert_eq!(row["documentation_model_version"], 2);
    assert_eq!(report["measurement_confidence"]["complete"], true);
    Ok(())
}

#[test]
fn hidden_parent_propagates_through_out_of_line_and_inline_modules() -> Result<()> {
    let root = fixture(&[
        (
            "src/lib.rs",
            "//! Visible crate.\n#[doc(hidden)] pub mod hidden;\n#[doc(hidden)] pub mod inline { pub mod nested; }\n/// Visible function.\npub fn visible() {}\n",
        ),
        ("src/hidden.rs", "pub struct Hidden; pub mod deeper;"),
        ("src/hidden/deeper.rs", "pub fn hidden() {}"),
        (
            "src/inline/nested.rs",
            "pub fn hidden_inline_descendant() {}",
        ),
    ])?;
    let report = measure(root.path(), "api-health", "api_health.json")?;
    let rows = report["records"].as_array().context("API rows")?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["path"], "src/lib.rs");
    assert_eq!(rows[0]["public_item_count"], 1);
    assert_eq!(rows[0]["documented_public_item_count"], 1);
    Ok(())
}

#[test]
fn generated_documentation_is_partial_with_null_totals_not_a_clean_zero() -> Result<()> {
    let root = fixture(&[(
        "src/lib.rs",
        r#"
#![doc = include_str!("crate.md")]
#[doc = include_str!("contract.md")]
pub unsafe fn contract_unknown() {}
#[cfg_attr(feature = "hide", doc(hidden))] pub struct Conditional;
create_items!();
"#,
    )])?;
    let report = measure(root.path(), "api-health", "api_health.json")?;
    let row = &report["records"][0];
    for field in [
        "public_item_count",
        "documented_public_item_count",
        "missing_documentation_count",
        "documentation_percent",
        "crate_level_documentation",
    ] {
        assert!(row[field].is_null(), "{field}: {row}");
    }
    assert_eq!(row["observed_public_item_count"], 2);
    assert_eq!(row["observed_documented_public_item_count"], 0);
    assert!(
        !row["documentation_limitations"]
            .as_array()
            .context("limitations")?
            .is_empty()
    );
    assert_eq!(report["measurement_confidence"]["complete"], false);
    assert_eq!(report["capabilities"][0]["status"], "partial");
    let reliability = measure(root.path(), "reliability", "reliability_findings.json")?;
    assert_eq!(reliability["measurement_confidence"]["complete"], false);
    assert!(
        reliability["records"]
            .as_array()
            .context("findings")?
            .is_empty()
    );
    Ok(())
}

#[test]
fn unsafe_methods_and_traits_require_substantive_markdown_contracts() -> Result<()> {
    let root = fixture(&[(
        "src/lib.rs",
        r#"
pub struct S;
impl S {
    /// The word safety is insufficient.
    pub unsafe fn absent() {}
    /// # Safety
    /// # Panics
    /// Unrelated content.
    pub unsafe fn empty() {}
    /// # Safety
    /// Caller must hold the lock.
    pub unsafe fn documented() {}
}
pub trait T {
    unsafe fn absent();
    /// ## Safety
    /// Caller must hold the lock.
    unsafe fn documented();
}
impl T for S { unsafe fn absent() {} unsafe fn documented() {} }
pub unsafe trait Missing {}
/// # Safety
/// Implementors must preserve the marker invariant.
pub unsafe trait Documented {}
"#,
    )])?;
    let report = measure(root.path(), "reliability", "reliability_findings.json")?;
    let findings = report["records"].as_array().context("findings")?;
    assert_eq!(findings.len(), 4, "{findings:?}");
    assert!(
        findings
            .iter()
            .all(|finding| finding["rule_id"] == "rust.safety.missing-safety-docs")
    );
    for kind in ["unsafe-method", "unsafe-trait-method", "unsafe-trait"] {
        assert!(
            findings.iter().any(|finding| finding["kind"] == kind),
            "{kind}"
        );
    }
    Ok(())
}

#[test]
fn real_comment_tokens_fix_long_rationales_without_accepting_strings() -> Result<()> {
    let root = fixture(&[(
        "src/lib.rs",
        r##"
fn operations() {
    // SAFETY: the four-line consumer contract starts here.
    // These handles are separately owned.
    // Their backing array stays alive.
    // No handle can be closed until the operation returns.
    let result = unsafe { wait() };
    /* SAFETY: The same invariant holds
     * throughout this second operation. */
    unsafe { wait() };
    // SAFETY: the caller supplies a live readable byte for this synchronous read.
    std::convert::identity(unsafe { *pointer });
    // SAFETY: this allocator delegates the unchanged runtime layout to System.
    record_allocated_ptr(unsafe { System.alloc(layout) }, layout);
    let fake = r#"// SAFETY: string text is not a rationale"#;
    unsafe { wait() };
    // SAFETY: This comment belongs to the other declaration.
    let other = 1;
    unsafe { wait() };
}
fn inline_argument(pointer: *const u8) -> u8 {
    // SAFETY: the caller supplies a live readable byte for this synchronous read.
    std::convert::identity(unsafe { *pointer })
}
"##,
    )])?;
    let report = measure(root.path(), "reliability", "reliability_findings.json")?;
    let findings = report["records"].as_array().context("findings")?;
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        findings
            .iter()
            .all(|finding| finding["rule_id"] == "rust.safety.undocumented-unsafe")
    );
    assert_eq!(report["measurement_confidence"]["complete"], true);
    Ok(())
}
