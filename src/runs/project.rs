//! Stable project identity and the project's Git state at run time.
use std::path::Path;
use std::process::Command;

use crate::util::{normalize_slashes, stable_hash};

/// How a project is keyed, plus the Git state of this run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Identity {
    pub(crate) project_id: String,
    pub(crate) root_commit: Option<String>,
    pub(crate) relative_root: Option<String>,
    pub(crate) revision: Option<String>,
    pub(crate) dirty: Option<bool>,
}

/// Identifies the project rooted at `root`. Inside Git the key is the
/// repository's first root commit plus the project's directory relative to
/// the top level, so it survives moving or re-cloning the checkout and is
/// shared by worktrees. Elsewhere it is the canonical path.
pub(crate) fn identify(root: &Path) -> Identity {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let top_level = git(&["rev-parse", "--show-toplevel"]).map(std::path::PathBuf::from);
    let root_commit = git(&["rev-list", "--max-parents=0", "HEAD"])
        .and_then(|roots| roots.lines().min().map(str::to_string));
    let relative_root = top_level.as_ref().map(|top| {
        let top = std::fs::canonicalize(top).unwrap_or_else(|_| top.clone());
        match root.strip_prefix(&top).map(normalize_slashes) {
            Ok(relative) if !relative.is_empty() => relative,
            _ => ".".to_string(),
        }
    });
    let project_id = match (&root_commit, &relative_root) {
        (Some(commit), Some(relative)) => stable_hash(&format!("git\0{commit}\0{relative}")),
        _ => stable_hash(&format!("path\0{}", normalize_slashes(&root))),
    };
    Identity {
        project_id,
        revision: git(&["rev-parse", "HEAD"]),
        dirty: git(&["status", "--porcelain", "--untracked-files=no"]).map(|out| !out.is_empty()),
        root_commit,
        relative_root,
    }
}

#[cfg(test)]
mod tests {
    use super::identify;

    fn git(root: &std::path::Path, args: &[&str]) -> anyhow::Result<()> {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .status()?;
        anyhow::ensure!(status.success(), "git {args:?}");
        Ok(())
    }

    #[test]
    fn git_projects_keep_their_key_across_clones_and_subdirectories_differ() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let origin = directory.path().join("origin");
        std::fs::create_dir_all(origin.join("crates/inner"))?;
        std::fs::write(origin.join("crates/inner/lib.rs"), "")?;
        git(&origin, &["init", "-q"])?;
        git(&origin, &["add", "."])?;
        git(&origin, &["commit", "-q", "-m", "first"])?;
        let first = identify(&origin);
        assert_eq!(first.relative_root.as_deref(), Some("."));
        assert_eq!(first.dirty, Some(false));
        assert_eq!(first.revision, first.root_commit);

        let clone = directory.path().join("clone");
        git(directory.path(), &["clone", "-q", "origin", "clone"])?;
        std::fs::write(clone.join("crates/inner/lib.rs"), "// edited")?;
        let cloned = identify(&clone);
        assert_eq!(
            cloned.project_id, first.project_id,
            "a clone is the same project"
        );
        assert_eq!(cloned.dirty, Some(true));

        let inner = identify(&clone.join("crates/inner"));
        assert_eq!(inner.relative_root.as_deref(), Some("crates/inner"));
        assert_ne!(inner.project_id, first.project_id);

        let outside = tempfile::tempdir()?;
        let plain = identify(outside.path());
        assert!(plain.root_commit.is_none() && plain.revision.is_none());
        assert_eq!(plain.project_id, identify(outside.path()).project_id);
        Ok(())
    }
}
