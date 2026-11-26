use super::diff;
use crate::producers::coverage::Stored;
use crate::test_support::source_project;
use anyhow::Result;
use std::{fs, process::Command};

#[test]
fn git_quoted_unicode_filename_is_included_in_scope() -> Result<()> {
    let root = tempfile::tempdir()?;
    #[cfg(not(windows))]
    path_matching_preserves_case_on_case_sensitive_filesystems(root.path())?;
    fs::create_dir(root.path().join("src"))?;
    let source = root.path().join("src/café file.rs");
    fs::write(&source, "pub fn before() {}\n")?;
    for args in [
        vec!["init", "-q"],
        vec!["config", "core.quotePath", "true"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "initial",
        ],
    ] {
        crate::command_runner::checked_output(
            Command::new("git").args(args).current_dir(root.path()),
            std::time::Duration::from_secs(10),
        )?;
    }
    fs::write(source, "pub fn after_() {}\n")?;
    let text = diff::read(root.path(), Some("HEAD"), None)?;
    let scope = diff::parse(&text)?;
    assert!(scope.paths.contains("src/café file.rs"));
    assert_eq!(scope.additions["src/café file.rs"], [[1, 1]]);
    Ok(())
}

#[test]
fn covered_context_does_not_inflate_changed_line_coverage() -> Result<()> {
    let (root, config) = source_project(Some("pub fn value() {}\n"))?;
    let publish = |complete: bool| {
        let mut rows = crate::measurement::Rows::default();
        rows.add(
            (1..=7)
                .map(|line| crate::schema::CoverageLine {
                    path: "src/lib.rs".into(),
                    line,
                    covered: line != 4,
                })
                .collect(),
        );
        crate::test_support::publish_rows(&config, "coverage", complete, rows)
    };
    let scope = diff::parse(
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,7 +1,7 @@\n one\n two\n three\n-old\n+new\n five\n six\n seven\n",
    )?;
    let changed = || Stored::changed_lines(&config, &scope.additions, &config.input_fingerprint());
    assert_eq!(changed()["status"], "unavailable");
    publish(true)?;
    let evidence = changed();
    assert_eq!(evidence["status"], "observed");
    assert_eq!(evidence["changed_executable_lines"], 1);
    assert_eq!(evidence["changed_covered_lines"], 0);
    assert_eq!(evidence["changed_line_coverage_percent"], 0.0);
    publish(false)?;
    assert_eq!(changed()["status"], "partial");
    publish(true)?;
    fs::write(root.path().join("src/lib.rs"), "pub fn changed() {}\n")?;
    assert_eq!(changed()["status"], "stale");
    Ok(())
}

#[cfg(not(windows))]
fn path_matching_preserves_case_on_case_sensitive_filesystems(
    root: &std::path::Path,
) -> Result<()> {
    let upper = root.join("Upper.rs");
    let lower = root.join("upper.rs");
    fs::write(&upper, "upper")?;
    fs::write(&lower, "lower")?;
    // macOS may have a case-insensitive filesystem even though it is Unix.
    if fs::read_to_string(&upper)? != fs::read_to_string(&lower)? {
        assert_ne!(super::path_key(upper), super::path_key(lower));
    }
    Ok(())
}
