//! How fully a project uses RQL: which capabilities apply, which are on,
//! which were declined with a reason, and how stale periodic checks are.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The checked-out commit, when the project is a Git work tree.
pub(crate) fn git_revision(root: &Path) -> Option<String> {
    crate::command_runner::checked_output(
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root),
        Duration::from_secs(10),
    )
    .ok()
    .map(|output| output.stdout.trim().to_string())
    .filter(|revision| !revision.is_empty())
}
