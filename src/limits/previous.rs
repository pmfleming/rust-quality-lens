//! The limits a project's config set in its previous commit: `HEAD` while
//! the config has uncommitted changes, otherwise `HEAD~1`. In CI on a merge
//! commit, `HEAD~1` is the base branch.
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::Config;

const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// The commit the project's limits were compared with, or why none was.
#[derive(Debug, Default, Serialize)]
pub(crate) struct Comparison {
    /// `HEAD` or `HEAD~1`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    /// The limits at that commit; empty when the config did not exist then,
    /// so the standard applied.
    #[serde(skip)]
    pub(crate) limits: Option<Config>,
}

pub(super) fn compare(config_file: Option<&Path>) -> Comparison {
    match previous(config_file) {
        Ok((revision, commit, limits)) => Comparison {
            revision: Some(revision.into()),
            commit: Some(commit),
            reason: None,
            limits: Some(limits),
        },
        Err(reason) => Comparison {
            reason: Some(reason),
            ..Comparison::default()
        },
    }
}

fn previous(config_file: Option<&Path>) -> Result<(&'static str, String, Config), String> {
    let file = config_file.ok_or("the project has no config file")?;
    let directory = file.parent().ok_or("the config file has no directory")?;
    let top = git(directory, &["rev-parse", "--show-toplevel"])
        .map_err(|_| "the config is not in a Git repository".to_string())?;
    let top = Path::new(top.trim());
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let file = canonical(file);
    let relative = file
        .strip_prefix(canonical(top))
        .map_err(|_| "the config is outside its Git repository".to_string())?;
    let relative = crate::util::normalize_slashes(relative);
    let changed = git(top, &["status", "--porcelain", "--", &relative])
        .map_err(|error| format!("reading the config's Git status: {error}"))?;
    let revision = if changed.trim().is_empty() {
        "HEAD~1"
    } else {
        "HEAD"
    };
    let commit = git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{revision}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("no commit {revision} to compare with"))?;
    // A config that did not exist then means the standard applied.
    let limits = match git(top, &["show", &format!("{revision}:{relative}")]) {
        Ok(text) => limits_from_toml(&text)?,
        Err(_) => Config::default(),
    };
    Ok((revision, commit.trim().to_string(), limits))
}

/// The `[limits]` table of a config file's text. Keys this binary does not
/// know are ignored: an earlier rqlens may have had other limits.
pub(super) fn limits_from_toml(text: &str) -> Result<Config, String> {
    let table = toml::from_str::<toml::Table>(text)
        .map_err(|error| format!("the previous config is not valid TOML: {error}"))?;
    let Some(limits) = table.get("limits") else {
        return Ok(Config::default());
    };
    let limits = limits
        .as_table()
        .ok_or("the previous config's limits is not a table")?;
    Ok(Config(
        limits
            .iter()
            .filter(|(id, _)| super::find(id).is_some())
            .filter_map(|(id, value)| {
                let value = value
                    .as_float()
                    .or_else(|| value.as_integer().map(|value| value as f64))?;
                Some((id.clone(), value))
            })
            .collect::<BTreeMap<_, _>>(),
    ))
}

fn git(directory: &Path, args: &[&str]) -> anyhow::Result<String> {
    let outcome = crate::command_runner::checked_output(
        Command::new("git").args(args).current_dir(directory),
        GIT_TIMEOUT,
    )?;
    Ok(outcome.stdout)
}
