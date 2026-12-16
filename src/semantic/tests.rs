use super::{definition_location, file_uri, percent_decode, percent_encode, uri_path};
use crate::config::LensConfig;
use crate::facts::{DependencyReferenceFact, FileFacts};
use anyhow::Context;
use serde_json::json;
use std::fs;

#[test]
fn macro_execution_requires_explicit_trust_and_does_not_repeat_feature_flags() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let mut config = required_config(root.path(), "trust-fixture")?;
    use crate::config::BuildMacros::{Always, Heavy, Never};
    // Only the configuration turns macros on; "heavy" only in a heavy pass.
    for (setting, heavy, enabled) in [
        (Never, false, false),
        (Never, true, false),
        (Always, false, true),
        (Always, true, true),
        (Heavy, false, false),
        (Heavy, true, true),
    ] {
        config.identity_build_macros = setting;
        config.heavy_pass = heavy;
        for offline in [false, true] {
            config.identity_offline = offline;
            let settings = super::analyzer_configuration(&config, None);
            assert_eq!(settings["procMacro"]["enable"], enabled);
            assert_eq!(settings["cargo"]["buildScripts"]["enable"], enabled);
            assert_eq!(settings["cargo"]["features"], "all");
            assert_eq!(
                settings["cargo"]["extraArgs"],
                if offline {
                    json!(["--offline"])
                } else {
                    json!([])
                }
            );
        }
    }
    Ok(())
}

#[test]
fn source_locations_and_file_uris_preserve_coordinates() -> anyhow::Result<()> {
    let path = "/tmp/a project/src/über.rs";
    assert_eq!(percent_decode(&percent_encode(path)).as_deref(), Some(path));
    let root = tempfile::tempdir()?;
    let path = root.path().join("a project.rs");
    fs::write(&path, "")?;
    let uri = file_uri(&path);
    assert!(uri.starts_with("file:///"));
    let decoded = uri_path(&uri).ok_or_else(|| anyhow::anyhow!("file URI should decode"))?;
    assert_eq!(fs::canonicalize(decoded)?, fs::canonicalize(path)?);
    let Some(location) = definition_location(&json!([{
        "targetUri": "file:///tmp/lib.rs",
        "targetSelectionRange": {"start": {"line": 4, "character": 7}, "end": {"line": 4, "character": 10}}
    }])) else {
        panic!("location should parse");
    };
    assert_eq!(location.line, 4);
    assert_eq!(location.character, 7);
    Ok(())
}

fn required_config(root: &std::path::Path, name: &str) -> anyhow::Result<LensConfig> {
    let path = root.join("rqlens.toml");
    fs::write(
        &path,
        format!(
            "project_name = '{name}'\nsource_roots = ['src']\n[rust]\nidentity_resolution = 'required'\n"
        ),
    )?;
    LensConfig::load(Some(path))
}

/// A fact of the `public_api` target of `semantic-fixture` for the file at
/// `path`, which refers to `references` as (path, line, column).
fn fixture_fact(
    path: &std::path::Path,
    module: &str,
    kind: &str,
    references: &[(&str, usize, usize)],
) -> FileFacts {
    let path = path.to_string_lossy();
    let mut fact = FileFacts::target_fact(&path, module, "semantic-fixture", "public_api");
    fact.target_kind = kind.into();
    fact.graph.dependency_references = references
        .iter()
        .map(|(raw, line, column)| DependencyReferenceFact {
            raw_path: (*raw).into(),
            line: *line,
            column: *column,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        })
        .collect();
    fact
}

#[test]
fn detached_project_resolves_and_caches_local_definitions() -> anyhow::Result<()> {
    if !super::analyzer_available() {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let source = |name: &str| root.path().join("src").join(name);
    let main = "fn main() { public_api::run(); }\n";
    crate::test_support::write_files(
        root.path(),
        &[
            (
                "src/lib.rs",
                "mod domain;\npub fn run() { domain::go(); }\n",
            ),
            ("src/domain.rs", "pub fn go() {}\n"),
            ("src/main.rs", main),
        ],
    )?;
    let mut config = required_config(root.path(), "semantic-fixture")?;
    config.identity_timeout_seconds = 20;
    let run = main.find("run").context("call position")?;
    let mut facts = vec![
        fixture_fact(&source("lib.rs"), "lib", "lib", &[("domain::go", 2, 23)]),
        fixture_fact(&source("domain.rs"), "domain", "module", &[]),
        fixture_fact(
            &source("main.rs"),
            "main",
            "bin",
            &[("public_api::run", 1, run)],
        ),
    ];

    let store = super::cache::Store::at(root.path().join("cache"));
    let first = super::resolve_current(&config, &store, &mut facts)?;
    assert_eq!(first.local_definition_count, 2);
    assert!(first.complete);
    let resolved = |fact: usize| &facts[fact].graph.resolved_dependencies[0];
    assert_eq!(
        resolved(0).symbol_identity.as_deref(),
        Some("semantic-fixture::public_api::domain::go")
    );
    assert_eq!(
        resolved(2).target_module_id.as_deref(),
        Some("semantic-fixture::public_api::lib")
    );
    let second = super::resolve_current(&config, &store, &mut facts)?;
    assert!(second.cache_hit);
    assert_eq!(second.duration_ms, 0);
    Ok(())
}

#[test]
fn query_detail_counts_requests_timeouts_and_skipped_references() {
    let mut counts = super::ResolutionCounts {
        resolved: 5,
        unresolved: 4,
        ..Default::default()
    };
    for (status, count) in [
        ("timeout", 2),
        ("error: rust-analyzer request timed out", 1),
        ("no_definition", 1),
    ] {
        counts.unresolved_by_status.insert(status.into(), count);
    }
    assert_eq!(
        counts.requests(),
        "7 requests, 1 timed out, 2 skipped at the deadline"
    );
}
