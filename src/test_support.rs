//! Shared temporary source projects for evidence/freshness tests.
use crate::config::LensConfig;
use anyhow::Result;
use std::fs;
use tempfile::TempDir;

/// `None` deliberately leaves the configured source directory absent.
/// Keep the returned directory alive for the lifetime of the configuration.
pub(crate) fn source_project(source: Option<&str>) -> Result<(TempDir, LensConfig)> {
    let root = tempfile::tempdir()?;
    if let Some(source) = source {
        fs::create_dir(root.path().join("src"))?;
        fs::write(root.path().join("src/lib.rs"), source)?;
    }
    let path = root.path().join("rqlens.toml");
    fs::write(&path, "source_roots = [\"src\"]\n")?;
    let config = LensConfig::load(Some(path))?;
    Ok((root, config))
}

/// Publishes typed rows for `tool` as `measure` would, with the given
/// completeness, against the project's current inputs.
pub(crate) fn publish_rows(
    config: &crate::config::LensConfig,
    tool: &str,
    complete: bool,
    rows: crate::measurement::Rows,
) -> anyhow::Result<()> {
    let snapshot = crate::measurement::InputSnapshot::capture(config);
    let confidence = serde_json::json!({"complete": complete, "partial": !complete});
    crate::store::Store::open(&config.output_dir)?.transaction(|transaction| {
        crate::measurement::publish_in(
            transaction,
            config,
            &snapshot,
            &crate::measurement::Publication::rows(tool.into(), confidence, rows),
        )
    })
}

/// `git <args>` in `root` as a fixed test identity; fails unless it succeeds.
pub(crate) fn git(root: &std::path::Path, args: &[&str]) -> Result<()> {
    crate::command_runner::checked_output(
        std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(root),
        std::time::Duration::from_secs(10),
    )?;
    Ok(())
}

/// Writes each `(path, text)` under `root`, creating parent directories.
pub(crate) fn write_files(root: &std::path::Path, files: &[(&str, &str)]) -> Result<()> {
    for (path, text) in files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
    }
    Ok(())
}
