//! rustdoc-backed type-health: macro-generated types and derived impls are
//! counted; types rustdoc cannot see stay syntax observations.
#[path = "support/evidence.rs"]
mod evidence;
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, process::Command};

const SOURCE: &str = r#"
macro_rules! make_type {
    ($name:ident) => {
        pub struct $name { pub a: u8 }
        impl $name { pub fn get(&self) -> u8 { self.a } }
    };
}
make_type!(Generated);
#[derive(Debug, Clone, Default)]
pub struct Derived { x: i32 }
impl Derived { pub fn x(&self) -> i32 { self.x } }
pub fn body() { struct Local; let _ = Local; }
"#;

fn measure(bootstrap: bool) -> Result<(tempfile::TempDir, Value)> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='type-inventory'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(root.path().join("src/lib.rs"), SOURCE)?;
    let config = root.path().join("rqlens.toml");
    fs::write(
        &config,
        "source_roots=['src']\n[rust]\nidentity_resolution='disabled'\ntype_inventory='rustdoc'\n",
    )?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command
        .args(["measure", "type-health", "--config"])
        .arg(&config)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("RUSTC_BOOTSTRAP");
    if bootstrap {
        command.env("RUSTC_BOOTSTRAP", "1");
    }
    let output = command.output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let document = evidence::document(&config, "type-health", "type_health")?;
    Ok((root, document))
}

fn row<'a>(document: &'a Value, name: &str) -> Result<&'a Value> {
    document["records"]
        .as_array()
        .context("type rows")?
        .iter()
        .find(|row| row["type_name"] == name)
        .with_context(|| format!("no type row for {name}"))
}

#[test]
fn rustdoc_inventory_counts_generated_types_and_derived_impls() -> Result<()> {
    let (_root, document) = measure(true)?;
    let confidence = &document["measurement_confidence"];
    assert_eq!(confidence["complete"], true, "{confidence}");
    let generated = row(&document, "Generated")?;
    assert_eq!(generated["backend"], "rustdoc-json");
    assert_eq!(generated["method_count"], 1);
    let derived = row(&document, "Derived")?;
    assert_eq!(derived["backend"], "rustdoc-json");
    // Inherent impl plus the Debug, Clone and Default derives.
    assert_eq!(derived["impl_block_count"], 4);
    assert_eq!(derived["method_count"], 4);
    let local = row(&document, "Local")?;
    assert_eq!(local["backend"], "syntax");
    Ok(())
}

#[test]
fn unavailable_rustdoc_support_is_partial_not_a_syntax_total() -> Result<()> {
    let (_root, document) = measure(false)?;
    let confidence = &document["measurement_confidence"];
    assert_eq!(confidence["complete"], false);
    assert!(
        confidence["missing_input"]
            .as_array()
            .is_some_and(|missing| !missing.is_empty()),
        "{confidence}"
    );
    assert!(row(&document, "Derived")?["method_count"].is_null());
    Ok(())
}
