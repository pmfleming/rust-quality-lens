//! `[history]`: the Git windows that maintenance evidence reads.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct HistoryConfig {
    pub(crate) window_days: u32,
    pub(crate) max_commit_files: usize,
    pub(crate) exclude_paths: Vec<String>,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            window_days: 90,
            max_commit_files: 50,
            exclude_paths: Vec::new(),
        }
    }
}

impl HistoryConfig {
    pub(super) fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.window_days > 0 && self.window_days <= 36500,
            "history.window_days must be between 1 and 36500"
        );
        anyhow::ensure!(
            self.max_commit_files > 0,
            "history.max_commit_files must be positive"
        );
        for path in &self.exclude_paths {
            anyhow::ensure!(
                !path.is_empty()
                    && !Path::new(path).is_absolute()
                    && !path.split('/').any(|part| matches!(part, ".." | "."))
                    && !path.contains(['*', '?', '\\']),
                "history.exclude_paths must be project-relative file/directory prefixes, not globs"
            );
        }
        Ok(())
    }
}
