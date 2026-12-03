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
