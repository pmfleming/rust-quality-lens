//! Shared CLI test plumbing: run the real binary from the repository, copy
//! checked-in fixture projects and read evidence from any output directory.
use anyhow::Context;
use serde_json::Value;
use std::fs;
use std::path::Path;

/// `rqlens <args>` from the repository root, which must succeed.
pub fn run(args: &[&str]) -> anyhow::Result<std::process::Output> {
    let mut command = crate::project::rqlens();
    command.args(args).current_dir(env!("CARGO_MANIFEST_DIR"));
    crate::project::expect(&mut command, true)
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

/// The Rust and TOML files of `tests/fixtures/<name>`, copied to a project.
pub fn copy_fixture(name: &str) -> anyhow::Result<crate::project::Project> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let project = crate::project::Project::empty()?;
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
            let relative = path.strip_prefix(&source)?.to_string_lossy();
            project.write(&relative, &fs::read_to_string(path)?)?;
        }
    }
    Ok(project)
}
