use super::{helper_binary, helper_target_dir};
use crate::facts::FileFacts;

/// `rust_facts` on `entry`, with `entry` as the legacy crate root and an
/// optional roots file.
fn facts_with_roots(
    helper: &std::path::Path,
    entry: &std::path::Path,
    roots_file: Option<&std::path::Path>,
) -> anyhow::Result<std::process::Output> {
    let paths = entry.with_file_name("paths.txt");
    std::fs::write(&paths, entry.to_string_lossy().as_bytes())?;
    let mut command = std::process::Command::new(helper);
    command
        .arg(&paths)
        .env("RQLENS_CRATE_ROOTS", std::env::join_paths([entry])?)
        .env_remove("RQLENS_CRATE_ROOTS_FILE");
    if let Some(path) = roots_file {
        command.env("RQLENS_CRATE_ROOTS_FILE", path);
    }
    Ok(command.output()?)
}

/// How many module files the entry declares, from a successful run.
fn module_files(output: &std::process::Output) -> anyhow::Result<usize> {
    anyhow::ensure!(output.status.success(), "rust_facts failed");
    let facts: Vec<FileFacts> = serde_json::from_slice(&output.stdout)?;
    Ok(facts[0].graph.module_files.len())
}

#[test]
fn crate_root_file_errors_are_reported_and_legacy_input_still_works() -> anyhow::Result<()> {
    let (root, config) = crate::test_support::source_project(Some(""))?;
    let entry = root.path().join("src/entry.rs");
    std::fs::write(&entry, "mod child;")?;
    std::fs::write(root.path().join("src/child.rs"), "")?;
    let helper = helper_binary(&config, "rust_facts")?;
    assert_eq!(module_files(&facts_with_roots(&helper, &entry, None)?)?, 1);

    let roots_file = root.path().join("roots.json");
    for (contents, error) in [(None, "reading"), (Some("invalid JSON"), "parsing")] {
        if let Some(contents) = contents {
            std::fs::write(&roots_file, contents)?;
        }
        let output = facts_with_roots(&helper, &entry, Some(&roots_file))?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(&format!("error {error} crate roots file")));
    }
    // An explicitly empty file must take precedence over the legacy roots.
    std::fs::write(&roots_file, "[]")?;
    let output = facts_with_roots(&helper, &entry, Some(&roots_file))?;
    assert_eq!(module_files(&output)?, 0);
    Ok(())
}

fn probe_helper(root: &std::path::Path, name: &str) -> anyhow::Result<crate::config::LensConfig> {
    let project = root.join(name);
    std::fs::create_dir_all(project.join("src"))?;
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = 'helper-probe'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n",
    )?;
    std::fs::write(
        project.join("src/main.rs"),
        format!("fn main() {{ println!(\"{name}\"); }}"),
    )?;
    let path = project.join("rqlens.toml");
    std::fs::write(
        &path,
        format!("project_root = '../project'\n[rust]\nhelper_manifest = '../{name}/Cargo.toml'\n"),
    )?;
    crate::config::LensConfig::load(Some(path))
}

#[test]
fn same_named_helpers_from_different_manifests_have_isolated_executables() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("project/src"))?;
    let mut binaries = Vec::new();
    for name in ["left", "right"] {
        let config = probe_helper(root.path(), name)?;
        let binary = helper_binary(&config, "helper-probe")?;
        assert!(binary.parent().is_some_and(|dir| dir.ends_with("release")));
        let before = config.input_fingerprint();
        assert_eq!(before["complete"], true);
        crate::util::write_preserving_mtime(
            &root.path().join(name).join("src/main.rs"),
            format!("fn main() {{ println!(\"{name}\"); }}\n"),
        )?;
        let after = config.input_fingerprint();
        assert_ne!(before["source_digest"], after["source_digest"]);
        assert_ne!(before["helper_digest"], after["helper_digest"]);
        assert_eq!(config.source_roots.len(), 1);
        let mut unresolved = config.clone();
        unresolved.helper_metadata = None;
        assert_eq!(unresolved.source_fingerprint()["complete"], false);
        assert!(!binary.starts_with(config.target_directory()));
        binaries.push((binary, name, helper_target_dir(&config.helper_manifest)));
    }
    assert_ne!(binaries[0].0, binaries[1].0);
    for (binary, expected, cache) in binaries {
        let output = crate::command_runner::checked_output(
            &mut std::process::Command::new(binary),
            std::time::Duration::from_secs(10),
        )?;
        assert_eq!(output.stdout.trim(), expected);
        std::fs::remove_dir_all(cache)?;
    }
    Ok(())
}

#[test]
fn indexed_targets_keep_order_ties_path_forms_and_fallbacks() -> anyhow::Result<()> {
    use super::{CargoTarget, CargoTargets, documentation_path, target_metadata};
    let (root, config) = crate::test_support::source_project(Some(""))?;
    let base = crate::util::canonical_or_original(root.path());
    std::fs::write(base.join("Cargo.toml"), "")?;
    std::fs::write(base.join("src/inner.rs"), "")?;
    let target = |src: &str, package: &str, name: &str, kind: &str| CargoTarget {
        src_path: base.join(src),
        manifest_dir: base.clone(),
        package_name: package.into(),
        target_name: name.into(),
        kind: kind.into(),
        identity_backend: "cargo_metadata".into(),
    };
    let targets = CargoTargets::new(vec![
        target("src/../src/lib.rs", "first", "lib", "lib"),
        target("src/lib.rs", "second", "suite", "test"),
        target("bin/MISSING.rs", "second", "gone", "bin"),
    ]);
    let path = |relative: &str| base.join(relative).to_string_lossy().into_owned();
    let names = |targets: Vec<&CargoTarget>| {
        let names = targets.iter().map(|target| target.target_name.clone());
        names.collect::<Vec<_>>()
    };
    // The canonical source path matches; the first target with it wins.
    let lib = target_metadata(&config, &path("src/lib.rs"), &targets);
    assert_eq!(
        (lib.package_name, lib.target_kind),
        ("first".into(), "lib".into())
    );
    let roots = targets.documentation_roots(&documentation_path(&path("src/lib.rs")));
    assert_eq!(names(roots), ["lib", "suite"]);
    // A path that cannot be canonicalised keeps its own form: the Cargo path
    // key ignores case, the documentation path does not.
    let missing = path("bin/missing.rs");
    assert_eq!(
        target_metadata(&config, &missing, &targets).target_name,
        "gone"
    );
    assert!(names(targets.documentation_roots(&documentation_path(&missing))).is_empty());
    // A module file belongs to the last target of its manifest directory, and
    // to the one target of that package whose directory contains it.
    let inner = target_metadata(&config, &path("src/inner.rs"), &targets);
    assert_eq!(
        (inner.package_name, inner.target_name),
        ("second".into(), "suite".into())
    );
    Ok(())
}

#[test]
fn test_modules_mark_their_descendants_in_the_same_package_only() {
    let fact = |package: &str, module_key: &str| {
        let mut fact = FileFacts::test_fact(&format!("src/{module_key}.rs"), module_key);
        fact.package_name = package.into();
        fact.items
            .quality_findings
            .push(crate::facts::QualityFindingFact {
                rule_id: "rule".into(),
                kind: "kind".into(),
                line: 1,
                message: String::new(),
                test_code: false,
            });
        fact
    };
    let mut facts = vec![
        fact("p", "a"),
        fact("p", "a::tests"),
        fact("p", "a::tests::deep"),
        fact("p", "a::testsuite"),
        fact("q", "a::tests"),
    ];
    facts[0]
        .graph
        .module_files
        .push(crate::facts::ModuleFileFact {
            module_key: "a::tests".into(),
            path: "src/a/tests.rs".into(),
            test_code: true,
            documentation_hidden: false,
            documentation_test_scope: false,
            documentation_scope_unknown: false,
        });
    super::mark_test_module_findings(&mut facts);
    let marked = facts
        .iter()
        .map(|fact| fact.items.quality_findings[0].test_code)
        .collect::<Vec<_>>();
    assert_eq!(marked, [false, true, true, false, false]);
}

#[test]
fn one_extraction_serves_sets_annotated_on_their_own() -> anyhow::Result<()> {
    let (root, config) = crate::test_support::source_project(Some("#[cfg(test)]\nmod tests;\n"))?;
    let lib = root.path().join("src/lib.rs");
    let tests = root.path().join("src/tests.rs");
    std::fs::write(
        &tests,
        "fn check(value: Option<u8>) -> u8 { value.unwrap() }\n",
    )?;
    let targets = super::CargoTargets::new(Vec::new());
    let mut extraction = super::Extraction::new(&config, &targets);
    extraction.extract(&[lib.clone(), tests.clone()])?;
    // Later sets reuse the records of that pass instead of reading again.
    std::fs::remove_file(&tests)?;
    let alone = extraction.annotated(std::slice::from_ref(&tests))?;
    let both = extraction.annotated(&[lib, tests])?;
    assert_eq!(alone[0].parse_status, "ok");
    // The test module is known as one only in the set that mounts it.
    let test_code = |facts: &[FileFacts], index: usize| {
        let findings = &facts[index].items.quality_findings;
        findings
            .iter()
            .map(|finding| finding.test_code)
            .collect::<Vec<_>>()
    };
    assert_eq!(test_code(&alone, 0), [false]);
    assert_eq!(test_code(&both, 1), [true]);
    Ok(())
}

#[test]
fn helpers_write_compact_json_and_lexical_scopes_only_on_request() -> anyhow::Result<()> {
    let (root, config) = crate::test_support::source_project(Some("mod inner { fn f() {} }\n"))?;
    let paths = root.path().join("paths.txt");
    std::fs::write(
        &paths,
        root.path().join("src/lib.rs").to_string_lossy().as_bytes(),
    )?;
    let run = |bin: &str, scopes: Option<&str>| -> anyhow::Result<serde_json::Value> {
        let mut command = std::process::Command::new(helper_binary(&config, bin)?);
        command.arg(&paths).env_remove("RQLENS_LEXICAL_SCOPES");
        if let Some(value) = scopes {
            command.env("RQLENS_LEXICAL_SCOPES", value);
        }
        let output = command.output()?;
        anyhow::ensure!(output.status.success(), "{bin} failed");
        let text = String::from_utf8(output.stdout)?;
        assert_eq!(text.lines().count(), 1, "{bin} writes one line");
        Ok(serde_json::from_str(&text)?)
    };
    let hashes = run("ast_hasher", None)?;
    assert!(hashes.is_array());
    let mut with_scopes = run("rust_facts", Some("1"))?;
    let records = with_scopes[0]
        .as_object_mut()
        .and_then(|facts| facts.remove("lexical_scopes"));
    let kinds = records
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .map(|records| {
            let kinds = records.iter().map(|record| record["kind"].clone());
            kinds.collect::<Vec<_>>()
        });
    assert_eq!(
        kinds,
        Some(
            ["module", "module", "function", "block"]
                .map(Into::into)
                .to_vec()
        ),
        "{records:?}"
    );
    assert_eq!(run("rust_facts", None)?, with_scopes);
    assert_eq!(run("rust_facts", Some("0"))?, with_scopes);
    Ok(())
}

#[test]
fn helper_chunks_need_enough_files_and_stay_within_the_cores() {
    use super::{MIN_HELPER_CHUNK, helper_chunk_size};
    assert_eq!(helper_chunk_size(1, 16), 1);
    assert_eq!(
        helper_chunk_size(2 * MIN_HELPER_CHUNK - 1, 16),
        2 * MIN_HELPER_CHUNK - 1
    );
    assert_eq!(
        helper_chunk_size(2 * MIN_HELPER_CHUNK, 16),
        MIN_HELPER_CHUNK
    );
    assert_eq!(helper_chunk_size(675, 16), 68);
    assert_eq!(helper_chunk_size(675, 4), 169);
    assert_eq!(helper_chunk_size(675, 0), 675);
}

#[test]
fn split_helper_runs_return_records_in_file_order() -> anyhow::Result<()> {
    let (root, config) = crate::test_support::source_project(Some(""))?;
    // Enough files for several helper processes on any machine with two cores.
    let files = (0..3 * super::MIN_HELPER_CHUNK)
        .rev()
        .map(|index| {
            let file = root.path().join(format!("src/file{index}.rs"));
            std::fs::write(&file, format!("pub fn value{index}() {{}}\n"))?;
            Ok(file)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let facts: Vec<FileFacts> =
        super::helper_json_for_files(&config, &files, "rust_facts", "test", &[])?;
    let paths = facts
        .iter()
        .map(|fact| fact.path.clone())
        .collect::<Vec<_>>();
    let expected = files
        .iter()
        .map(crate::util::normalize_slashes)
        .collect::<Vec<_>>();
    assert_eq!(paths, expected);
    Ok(())
}
