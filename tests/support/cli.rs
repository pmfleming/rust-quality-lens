//! Shared CLI test plumbing: run the real binary, measure checked-in or
//! generated fixture projects, and read their evidence back.
use anyhow::Context;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn rqlens() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rqlens"))
}

pub fn run(args: &[&str]) -> anyhow::Result<std::process::Output> {
    let output = Command::new(rqlens())
        .env("RQLENS_RUNS_DB", "off")
        .env(
            "RQLENS_CACHE_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
        )
        .args(args)
        .current_dir(repo_root())
        .output()
        .context("rqlens command should run")?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

// All CLI fixtures use the same analysis layout; keep invocation and lookup together.
pub fn measure_fixture(tool: &str, config: &str) -> anyhow::Result<PathBuf> {
    run(&["measure", tool, "--config", config])?;
    Ok(repo_root()
        .join(config)
        .parent()
        .context("fixture config has a parent")?
        .join("target/analysis"))
}

pub fn json_array(value: &Value) -> anyhow::Result<&Vec<Value>> {
    value.as_array().context("expected a JSON array")
}

/// Rows from the evidence database in `analysis`, through the public CLI.
pub fn query(analysis: &Path, sql: &str) -> anyhow::Result<Vec<Value>> {
    let output = run(&[
        "query",
        "--output-dir",
        analysis.to_str().context("analysis path")?,
        sql,
    ])?;
    serde_json::from_slice(&output.stdout).context("query rows should parse")
}

pub fn query_one(analysis: &Path, sql: &str) -> anyhow::Result<Value> {
    query(analysis, sql)?
        .into_iter()
        .next()
        .with_context(|| format!("no rows for {sql}"))
}

pub fn fixture_root(name: &str) -> anyhow::Result<PathBuf> {
    let root = repo_root().join("target/test-fixtures").join(name);
    if root.exists() {
        fs::remove_dir_all(&root).context("old test fixture should be removable")?;
    }
    fs::create_dir_all(root.join("src")).context("test fixture src should be created")?;
    Ok(root)
}

pub fn copy_fixture(name: &str) -> anyhow::Result<tempfile::TempDir> {
    let source = repo_root().join("tests/fixtures").join(name);
    let project = tempfile::tempdir()?;
    let files = walkdir::WalkDir::new(&source)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != "target");
    for entry in files {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext == "rs" || ext == "toml")
        {
            let output = project.path().join(path.strip_prefix(&source)?);
            fs::create_dir_all(output.parent().context("fixture file parent")?)?;
            fs::copy(path, output)?;
        }
    }
    Ok(project)
}

pub fn write_files(root: &Path, files: &[(&str, &str)]) -> anyhow::Result<()> {
    files
        .iter()
        .try_for_each(|(path, text)| {
            let path = root.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, text)
        })
        .context("fixture files should be written")?;

    Ok(())
}
