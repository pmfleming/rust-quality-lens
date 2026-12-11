//! With rust-analyzer: whole resolutions through the cache, cold and warm.
use super::{LIBRARY, MANIFEST, Store, fixture_facts, load, write_config, write_fixture};
use crate::semantic::{analyzer_available, resolve_current};
use crate::util::write_preserving_mtime;
use serde_json::{Value, json};
use std::path::Path;

/// Resolves the fixture at `root` with entries in `store`: whether it was
/// a hit, and the summary on the wire with each file's results.
fn resolution(root: &Path, store: &Store) -> anyhow::Result<(bool, Value)> {
    let config = load(root)?;
    let mut facts = fixture_facts(root);
    let summary = resolve_current(&config, store, &mut facts)?;
    let results = facts.iter().map(|fact| &fact.graph.resolved_dependencies);
    let results = results.collect::<Vec<_>>();
    Ok((summary.cache_hit, json!([summary.to_json(), results])))
}

/// A second output directory with other lens settings, and a second
/// checkout at another path, hit and get what a cold resolution there gets.
#[test]
fn another_output_directory_or_checkout_hits_with_cold_results() -> anyhow::Result<()> {
    if !analyzer_available() {
        return Ok(());
    }
    let base = tempfile::tempdir()?;
    let (first, second) = (base.path().join("first"), base.path().join("second"));
    write_fixture(&first, "out-a")?;
    write_fixture(&second, "out-a")?;
    let store = Store::at(base.path().join("cache"));
    let (hit, cold) = resolution(&first, &store)?;
    assert!(!hit);
    assert_eq!(cold[1][0][0]["status"], "resolved_local");
    write_config(&first, "out-b", "[limits]\nmax_file_source_lines = 800\n")?;
    let (hit, warm) = resolution(&first, &store)?;
    assert!(hit, "another output directory and lens settings");
    assert_eq!(warm, cold);
    let (hit, copied) = resolution(&second, &store)?;
    assert!(hit, "another checkout of the same content");
    let (hit, fresh) = resolution(&second, &Store::at(base.path().join("fresh")))?;
    assert!(!hit);
    assert_eq!(copied, fresh);
    assert_ne!(copied, cold, "paths are rebased to the checkout");
    Ok(())
}

/// A Rust source edit and a manifest edit are misses.
#[test]
fn source_and_manifest_edits_miss() -> anyhow::Result<()> {
    if !analyzer_available() {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    write_fixture(root.path(), "out")?;
    let store = Store::at(root.path().join("cache"));
    assert!(!resolution(root.path(), &store)?.0);
    assert!(resolution(root.path(), &store)?.0);
    let source = root.path().join("src/lib.rs");
    write_preserving_mtime(&source, format!("{LIBRARY}// edited\n"))?;
    assert!(!resolution(root.path(), &store)?.0, "a Rust source edit");
    let manifest = root.path().join("Cargo.toml");
    write_preserving_mtime(&manifest, format!("{MANIFEST}description = 'x'\n"))?;
    assert!(!resolution(root.path(), &store)?.0, "a manifest edit");
    Ok(())
}
