use super::{
    definition_location, file_uri, percent_decode, percent_encode, resolve, uri_path,
    utf16_column_to_byte,
};
use crate::config::LensConfig;
use crate::facts::{DependencyReferenceFact, FileFacts};
use anyhow::Context;
use serde_json::json;
use std::fs;
use std::process::Command;

// Script the incoming stream independently of the writable transport.
#[test]
#[cfg(unix)]
fn waiter_handles_interleaved_requests_errors_and_deadlines() -> anyhow::Result<()> {
    use std::{
        process::Stdio,
        sync::mpsc,
        time::{Duration, Instant},
    };
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let (sender, receiver) = mpsc::channel();
    let mut client = super::LspClient {
        stdin: child.stdin.take().context("script transport stdin")?,
        child,
        receiver,
        next_id: 1,
        configuration: json!({"cargo": {"offline": true}}),
    };
    for message in [
        json!({"id": "config", "method": "workspace/configuration", "params": {"items": [{"section": "rust-analyzer.cargo"}]}}),
        json!({"id": 99, "result": "unrelated"}),
        json!({"method": "notification"}),
        json!({"id": 1, "result": "accepted"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": false}}),
        json!({"id": "folders", "method": "workspace/workspaceFolders"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": true, "health": "ok"}}),
        json!({"id": 2, "error": "scripted failure"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": true, "health": "error", "message": "loading failed"}}),
        json!({"id": 3}),
    ] {
        sender.send(Ok(message))?;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    assert_eq!(client.request("test", json!({}), deadline)?, "accepted");
    client.wait_until_ready(deadline)?;
    assert!(client.request("test", json!({}), deadline).is_err());
    assert!(client.wait_until_ready(deadline).is_err());
    assert!(client.request("test", json!({}), deadline)?.is_null());
    assert!(client.wait_until_ready(Instant::now()).is_err());
    drop(sender);
    assert!(client.wait_until_ready(deadline).is_err());
    Ok(())
}

#[test]
fn cache_keys_cover_contents_member_manifests_and_configuration() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("src"))?;
    fs::create_dir_all(root.path().join("member"))?;
    let source = root.path().join("src/lib.rs");
    fs::write(&source, "pub fn before() {}")?;
    let manifest = root.path().join("member/Cargo.toml");
    fs::write(&manifest, "before")?;
    let config_path = root.path().join("rqlens.toml");
    fs::write(&config_path, "source_roots = [\"src\"]\n")?;
    let mut config = LensConfig::load(Some(config_path))?;
    let key = |config: &LensConfig| {
        super::fingerprint(config, sources(config).as_deref(), &[], Some("analyzer-v1"))
    };
    let snapshot = sources(&config);
    assert!(super::sources_unchanged(&config, snapshot.as_deref()));
    for path in [&source, &manifest] {
        let before = key(&config);
        let text = fs::read_to_string(path)?.replace("before", "after_");
        crate::util::write_preserving_mtime(path, text)?;
        assert!(
            !super::sources_unchanged(&config, snapshot.as_deref()),
            "no entry for changed sources"
        );
        assert_ne!(before, key(&config));
    }
    let before = key(&config);
    config.identity_build_macros = true;
    assert_ne!(before, key(&config));
    let protocol = root.path().join("protocol.xml");
    fs::write(&protocol, "<protocol name='before' />")?;
    config
        .fingerprint_inputs
        .push(protocol.to_string_lossy().into_owned());
    let before = key(&config);
    crate::util::write_preserving_mtime(&protocol, "<protocol name='after_' />")?;
    assert_ne!(before, key(&config));
    let before = key(&config);
    config.verification.all_features = true;
    assert_ne!(before, key(&config));
    config
        .source_roots
        .push(root.path().join("missing").to_string_lossy().into_owned());
    assert!(key(&config).is_none());
    Ok(())
}

#[test]
fn macro_execution_requires_explicit_trust_and_does_not_repeat_feature_flags() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let mut config = required_config(root.path(), "trust-fixture")?;
    for enabled in [false, true] {
        config.identity_build_macros = enabled;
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
    assert_eq!(utf16_column_to_byte("a🦀b", 3), 5);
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

#[test]
fn detached_project_resolves_and_caches_local_definitions() -> anyhow::Result<()> {
    if crate::command_runner::checked_output(
        Command::new("rust-analyzer").arg("--version"),
        std::time::Duration::from_secs(3),
    )
    .is_err()
    {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("src"))?;
    fs::write(
        root.path().join("src/lib.rs"),
        "mod domain;\npub fn run() { domain::go(); }\n",
    )?;
    fs::write(root.path().join("src/domain.rs"), "pub fn go() {}\n")?;
    let mut config = required_config(root.path(), "semantic-fixture")?;
    config.identity_timeout_seconds = 20;
    let library_path = root.path().join("src/lib.rs").to_string_lossy().to_string();
    let mut library = FileFacts::test_fact(&library_path, "lib");
    library.package_name = "semantic-fixture".to_string();
    library.target_name = "public_api".to_string();
    library.module_id = "semantic-fixture::public_api::lib".to_string();
    library.target_kind = "lib".to_string();
    library
        .graph
        .dependency_references
        .push(DependencyReferenceFact {
            raw_path: "domain::go".to_string(),
            line: 2,
            column: 23,
        });
    let domain_path = root
        .path()
        .join("src/domain.rs")
        .to_string_lossy()
        .to_string();
    let mut domain = FileFacts::test_fact(&domain_path, "domain");
    domain.package_name = "semantic-fixture".to_string();
    domain.target_name = "public_api".to_string();
    domain.module_id = "semantic-fixture::public_api::domain".to_string();
    let body = "fn main() { public_api::run(); }\n";
    let main_path = root.path().join("src/main.rs");
    fs::write(&main_path, body)?;
    let mut binary = FileFacts::test_fact(&main_path.to_string_lossy(), "main");
    binary.package_name = library.package_name.clone();
    binary.target_name = library.target_name.clone();
    binary.target_kind = "bin".into();
    binary.module_id = "semantic-fixture::public_api::main".into();
    binary
        .graph
        .dependency_references
        .push(DependencyReferenceFact {
            raw_path: "public_api::run".into(),
            line: 1,
            column: body.find("run").context("call position")?,
        });
    let mut facts = vec![library, domain, binary];

    let first = resolve(&config, sources(&config).as_deref(), &mut facts)?;
    assert_eq!(first.local_definition_count, 2);
    assert!(first.complete);
    assert_eq!(
        facts[0].graph.resolved_dependencies[0]
            .symbol_identity
            .as_deref(),
        Some("semantic-fixture::public_api::domain::go")
    );
    assert_eq!(
        facts[2].graph.resolved_dependencies[0]
            .target_module_id
            .as_deref(),
        Some("semantic-fixture::public_api::lib")
    );
    let second = resolve(&config, sources(&config).as_deref(), &mut facts)?;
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

/// The source digest an input snapshot of `config` would record: `None`
/// unless every source input was read.
pub(super) fn sources(config: &LensConfig) -> Option<String> {
    let source = config.source_fingerprint();
    let digest = source["digest"].as_str().map(str::to_string);
    digest.filter(|_| source["complete"] == true)
}
