use super::{ENTRIES_PER_PROJECT, Key, Store};
use crate::config::{BuildMacros, LensConfig};
use crate::facts::{DependencyReferenceFact, FileFacts, ResolvedDependencyFact};
use crate::semantic::{IdentityResolutionSummary, current_key};
use crate::util::{canonical_key, write_preserving_mtime};
use std::fs;
use std::path::{Path, PathBuf};

const MANIFEST: &str = "[package]\nname = 'cache-fixture'\nversion = '0.1.0'\nedition = '2024'\n[lib]\nname = 'cache_fixture'\n";
const LIBRARY: &str = "mod domain;\npub fn run() { domain::go(); }\n";

/// A Cargo package whose library calls a function of its `domain` module,
/// measured into `output` by `rqlens.toml`.
fn write_fixture(root: &Path, output: &str) -> anyhow::Result<()> {
    fs::create_dir_all(root.join("src"))?;
    fs::write(root.join("Cargo.toml"), MANIFEST)?;
    fs::write(root.join("src/lib.rs"), LIBRARY)?;
    fs::write(root.join("src/domain.rs"), "pub fn go() {}\n")?;
    fs::write(root.join("CHANGELOG.md"), "# Changes\n")?;
    write_config(root, output, "")
}

fn write_config(root: &Path, output: &str, extra: &str) -> anyhow::Result<()> {
    let config = format!(
        "project_name = 'cache-fixture'\nsource_roots = ['src']\noutput_dir = '{output}'\n{extra}"
    );
    Ok(fs::write(root.join("rqlens.toml"), config)?)
}

fn load(root: &Path) -> anyhow::Result<LensConfig> {
    LensConfig::load(Some(root.join("rqlens.toml")))
}

/// The facts of the fixture at `root`: `domain::go` in the library root
/// refers to the `domain` module.
fn fixture_facts(root: &Path) -> Vec<FileFacts> {
    let fact = |file: &str, module: &str| {
        let path = root.join("src").join(file);
        FileFacts::target_fact(
            &path.to_string_lossy(),
            module,
            "cache-fixture",
            "cache_fixture",
        )
    };
    let mut library = fact("lib.rs", "lib");
    library.target_kind = "lib".into();
    library
        .graph
        .dependency_references
        .push(DependencyReferenceFact {
            raw_path: "domain::go".into(),
            line: 2,
            column: 23,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        });
    vec![library, fact("domain.rs", "domain")]
}

fn key_of(config: &LensConfig, facts: &[FileFacts]) -> Option<Key> {
    current_key(config, facts, Some("analyzer-v1"))
}

/// The candidates of the fixture: all its references.
fn fixture_candidates(facts: &[FileFacts]) -> Vec<Vec<DependencyReferenceFact>> {
    let references = |fact: &FileFacts| fact.graph.dependency_references.clone();
    facts.iter().map(references).collect()
}

fn digest(config: &LensConfig) -> Option<String> {
    let facts = fixture_facts(&config.project_root);
    key_of(config, &facts).map(|key| key.digest)
}

/// Lens settings, the output directory and non-Rust documents leave the
/// key alone; Rust sources, manifests and analyzer settings change it.
#[test]
fn key_follows_analyzer_inputs_not_lens_settings() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(root.path(), "out-a")?;
    let first = digest(&load(root.path())?);
    assert!(first.is_some());
    fs::write(root.path().join("CHANGELOG.md"), "# Changes\n\n- More.\n")?;
    let extra = "[limits]\nmax_file_source_lines = 800\n[verification]\ntimeout_seconds = 30\n";
    write_config(root.path(), "out-b", extra)?;
    assert_eq!(digest(&load(root.path())?), first, "lens settings only");
    let source = root.path().join("src/lib.rs");
    write_preserving_mtime(&source, LIBRARY.replace("run", "ran"))?;
    let edited = digest(&load(root.path())?);
    assert_ne!(edited, first, "a Rust source edit");
    let manifest = root.path().join("Cargo.toml");
    write_preserving_mtime(&manifest, format!("{MANIFEST}description = 'x'\n"))?;
    let mut config = load(root.path())?;
    let manifest_edited = digest(&config);
    assert_ne!(manifest_edited, edited, "a manifest edit");
    config.identity_build_macros = BuildMacros::Heavy;
    assert_eq!(
        digest(&config),
        manifest_edited,
        "a light pass builds nothing"
    );
    config.heavy_pass = true;
    let heavy = digest(&config);
    assert_ne!(heavy, manifest_edited, "build scripts and macros");
    config.identity_build_macros = BuildMacros::Always;
    config.heavy_pass = false;
    assert_eq!(digest(&config), heavy, "as a heavy pass of `heavy`");
    Ok(())
}

/// Declared generator inputs count only when build scripts and procedural
/// macros run; an input that cannot be read means no key at all.
#[test]
fn generator_inputs_count_with_macros_and_unread_inputs_prevent_a_key() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(root.path(), "out")?;
    let protocol = root.path().join("protocol.xml");
    fs::write(&protocol, "<protocol name='before' />")?;
    let mut config = load(root.path())?;
    config
        .fingerprint_inputs
        .push(protocol.to_string_lossy().into_owned());
    for macros in [false, true] {
        config.identity_build_macros = if macros {
            BuildMacros::Always
        } else {
            BuildMacros::Never
        };
        fs::write(&protocol, "<protocol name='before' />")?;
        let before = digest(&config);
        write_preserving_mtime(&protocol, "<protocol name='after_' />")?;
        assert_eq!(digest(&config) != before, macros);
    }
    let missing = root.path().join("missing").to_string_lossy().into_owned();
    config.source_roots.push(missing);
    assert!(digest(&config).is_none());
    let config = load(root.path())?;
    assert!(current_key(&config, &fixture_facts(root.path()), None).is_none());
    Ok(())
}

/// What a resolution of the fixture at `root` records: `domain::go` in
/// `src/domain.rs`, and the summary of that.
fn resolved(root: &Path, facts: &mut [FileFacts], status: &str) -> IdentityResolutionSummary {
    let target = Path::new(&canonical_key(root)).join("src/domain.rs");
    let reference = &facts[0].graph.dependency_references[0];
    facts[0].graph.resolved_dependencies = vec![ResolvedDependencyFact {
        raw_path: reference.raw_path.clone(),
        line: reference.line,
        column: reference.column,
        status: status.into(),
        backend: "rust_analyzer".into(),
        target_path: Some(crate::util::normalize_slashes(target)),
        target_module_id: Some("cache-fixture::cache_fixture::domain".into()),
        target_module_key: Some("domain".into()),
        symbol_identity: Some("cache-fixture::cache_fixture::domain::go".into()),
    }];
    let mut summary = IdentityResolutionSummary::disabled(Default::default(), 1);
    summary.backend = "rust_analyzer".into();
    summary.available = true;
    summary.unresolved_by_status = match status {
        "resolved_local" => Default::default(),
        _ => [(status.to_string(), 1)].into(),
    };
    summary
}

/// An entry stored from one checkout restores in a copy at another path
/// with paths rebased there; one whose payload changed is a miss.
#[test]
fn entries_restore_in_another_checkout_and_fail_their_integrity_check_when_altered()
-> anyhow::Result<()> {
    let base = tempfile::tempdir()?;
    let (first, second) = (base.path().join("first"), base.path().join("second"));
    write_fixture(&first, "out")?;
    write_fixture(&second, "elsewhere")?;
    let store = Store::at(base.path().join("cache"));
    let mut facts = fixture_facts(&first);
    let config = load(&first)?;
    let stored_key = key_of(&config, &facts).ok_or_else(|| anyhow::anyhow!("a key"))?;
    let summary = resolved(&first, &mut facts, "resolved_local");
    assert!(store.store(&stored_key, &facts, &summary)?);
    let other = load(&second)?;
    let mut copied = fixture_facts(&second);
    let other_key = key_of(&other, &copied).ok_or_else(|| anyhow::anyhow!("a key"))?;
    assert_eq!(other_key.digest, stored_key.digest);
    let candidates = fixture_candidates(&copied);
    let restored = store.restore(&other_key, &mut copied, &candidates);
    assert!(restored.is_some_and(|summary| summary.cache_hit));
    let mut expected = fixture_facts(&second);
    resolved(&second, &mut expected, "resolved_local");
    assert_eq!(
        copied[0].graph.resolved_dependencies,
        expected[0].graph.resolved_dependencies
    );
    let path = store.path(&stored_key);
    let text = fs::read_to_string(&path)?;
    fs::write(&path, text.replace("domain::go", "domain::gone"))?;
    let candidates = fixture_candidates(&facts);
    assert!(
        store
            .restore(&stored_key, &mut facts, &candidates)
            .is_none()
    );
    Ok(())
}

/// A result outside the project and every root the key covers may depend
/// on where the checkout is: its entry restores only in that checkout.
#[test]
fn entries_with_uncovered_absolute_targets_stay_with_their_checkout() -> anyhow::Result<()> {
    let base = tempfile::tempdir()?;
    let (first, second) = (base.path().join("first"), base.path().join("second"));
    write_fixture(&first, "out")?;
    write_fixture(&second, "out")?;
    let store = Store::at(base.path().join("cache"));
    let restores = |root: &Path| -> anyhow::Result<bool> {
        let config = load(root)?;
        let mut facts = fixture_facts(root);
        let key = key_of(&config, &facts).ok_or_else(|| anyhow::anyhow!("a key"))?;
        let candidates = fixture_candidates(&facts);
        Ok(store.restore(&key, &mut facts, &candidates).is_some())
    };
    let config = load(&first)?;
    let mut facts = fixture_facts(&first);
    let stored_key = key_of(&config, &facts).ok_or_else(|| anyhow::anyhow!("a key"))?;
    let summary = resolved(&first, &mut facts, "resolved_local");
    let outside = base.path().join("shared/included.rs");
    facts[0].graph.resolved_dependencies[0].target_path = Some(outside.to_string_lossy().into());
    store.store(&stored_key, &facts, &summary)?;
    assert!(restores(&first)?);
    assert!(!restores(&second)?);
    Ok(())
}

/// Results the deadline cut short or an error ended are never stored.
#[test]
fn timed_out_and_failed_resolutions_are_not_stored() -> anyhow::Result<()> {
    let base = tempfile::tempdir()?;
    write_fixture(base.path(), "out")?;
    let cache = base.path().join("cache");
    let store = Store::at(cache.clone());
    let config = load(base.path())?;
    let mut facts = fixture_facts(base.path());
    let stored_key = key_of(&config, &facts).ok_or_else(|| anyhow::anyhow!("a key"))?;
    for status in ["timeout", "error: rust-analyzer request timed out"] {
        let summary = resolved(base.path(), &mut facts, status);
        assert!(!store.store(&stored_key, &facts, &summary)?);
    }
    assert!(!cache.exists());
    let summary = resolved(base.path(), &mut facts, "unresolved");
    assert!(store.store(&stored_key, &facts, &summary)?);
    Ok(())
}

/// A project keeps its most recently used entries: a restored entry
/// outlives newer ones that were not used since.
#[test]
fn eviction_keeps_the_most_recently_used_entries_of_a_project() -> anyhow::Result<()> {
    let base = tempfile::tempdir()?;
    write_fixture(base.path(), "out")?;
    let store = Store::at(base.path().join("cache"));
    let mut written = Vec::<PathBuf>::new();
    for version in 0..=ENTRIES_PER_PROJECT {
        let source = format!("{LIBRARY}// version {version}\n");
        write_preserving_mtime(&base.path().join("src/lib.rs"), source)?;
        let config = load(base.path())?;
        let mut facts = fixture_facts(base.path());
        let stored_key = key_of(&config, &facts).ok_or_else(|| anyhow::anyhow!("a key"))?;
        if version == ENTRIES_PER_PROJECT {
            // Use the oldest entry, so that the second oldest goes instead.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let oldest = fs::File::options().write(true).open(&written[0])?;
            oldest.set_modified(std::time::SystemTime::now())?;
        }
        let summary = resolved(base.path(), &mut facts, "resolved_local");
        store.store(&stored_key, &facts, &summary)?;
        written.push(store.path(&stored_key));
    }
    let kept = written.iter().map(|path| path.exists()).collect::<Vec<_>>();
    let mut expected = vec![true; ENTRIES_PER_PROJECT + 1];
    expected[1] = false;
    assert_eq!(kept, expected);
    Ok(())
}

#[path = "live_tests.rs"]
mod live;
