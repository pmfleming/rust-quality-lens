//! End-to-end authored documentation/safety evidence and abstention regressions.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
use anyhow::{Context, Result};
use project::Project;
use serde_json::Value;

/// A library named `native-docs-fixture` whose `src/lib.rs` is `source`.
fn fixture(source: &str) -> Result<Project> {
    Project::analysed(
        "native-docs-fixture",
        source,
        "[rust]\nidentity_resolution = 'disabled'\n",
    )
}

/// The API documentation evidence of a fresh `measure api-health`.
fn api_health(root: &Project) -> Result<Value> {
    let mut command = root.command(&["measure", "api-health"]);
    command
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    project::expect(&mut command, true)?;
    evidence::api_health(&root.config_path())
}

/// Measures reliability; whether it is complete, and its findings.
fn reliability(root: &Project) -> Result<(bool, Vec<Value>)> {
    root.run(&["measure", "reliability"])?;
    let complete = root.row("SELECT complete FROM artifact WHERE tool = 'reliability'")?;
    let findings = root.query("SELECT * FROM finding WHERE tool = 'reliability'")?;
    Ok((complete["complete"] == 1, findings))
}

#[test]
fn original_empty_hidden_and_inherent_method_probes_count_honestly() -> Result<()> {
    let root = fixture(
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
    )?;
    let report = api_health(&root)?;
    let rows = report["records"].as_array().context("API rows")?;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["public_item_count"], 9);
    assert_eq!(row["documented_public_item_count"], 5);
    assert_eq!(row["missing_documentation_count"], 4);
    assert_eq!(row["crate_level_documentation"], true);
    assert_eq!(report["measurement_confidence"]["complete"], true);
    Ok(())
}

#[test]
fn generated_documentation_is_partial_with_null_totals_not_a_clean_zero() -> Result<()> {
    let root = fixture(
        r#"
#![doc = include_str!("crate.md")]
#[doc = include_str!("contract.md")]
pub unsafe fn contract_unknown() {}
#[cfg_attr(feature = "hide", doc(hidden))] pub struct Conditional;
create_items!();
"#,
    )?;
    let report = api_health(&root)?;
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
        !row["limitations"]
            .as_str()
            .context("limitations")?
            .is_empty()
    );
    assert_eq!(report["measurement_confidence"]["complete"], false);
    let (complete, findings) = reliability(&root)?;
    assert!(!complete);
    assert!(findings.is_empty());
    Ok(())
}

#[test]
fn unsafe_methods_and_traits_require_substantive_markdown_contracts() -> Result<()> {
    let root = fixture(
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
    )?;
    let (_, findings) = reliability(&root)?;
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
    let root = fixture(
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
    )?;
    let (complete, findings) = reliability(&root)?;
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(
        findings
            .iter()
            .all(|finding| finding["rule_id"] == "rust.safety.undocumented-unsafe")
    );
    assert!(complete);
    Ok(())
}
