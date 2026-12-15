//! Coverage keeps the previous run's instrumented build (cleaning only its
//! profiles) when that run completed for the same manifests, settings and
//! targets and nothing else wrote executables since; otherwise, and with
//! `--no-reuse`, it cleans the build as `cargo llvm-cov` does by default.
#![cfg(unix)]
#[path = "support/fake.rs"]
pub mod fake;
#[path = "support/project.rs"]
pub mod project;
use anyhow::Result;
use fake::NO_TRIGGER;
use project::Project;

/// How a faked `measure coverage` ran cargo-llvm-cov: `kept` (profiles
/// cleaned, `--no-clean`) or `cleaned` (the default run).
fn coverage(
    project: &Project,
    history: &std::path::Path,
    args: &[&str],
    export: &str,
) -> Result<&'static str> {
    let mut all = vec!["measure", "coverage"];
    all.extend_from_slice(args);
    let measured = fake::faked(
        project,
        history,
        &all,
        NO_TRIGGER,
        &[("FAKE_COVERAGE", export)],
    )?;
    measured.succeeded()?;
    let calls = measured.calls;
    let kept = calls
        .iter()
        .any(|call| call == "llvm-cov clean --profraw-only")
        && calls
            .iter()
            .any(|call| call.starts_with("llvm-cov --no-clean --json"));
    let cleaned = calls.iter().any(|call| call.starts_with("llvm-cov --json"));
    anyhow::ensure!(kept != cleaned, "{calls:?}");
    Ok(if kept { "kept" } else { "cleaned" })
}

#[test]
fn coverage_keeps_its_build_only_where_it_was_built_for_the_same_inputs() -> Result<()> {
    let project = Project::library("kept-build", "pub fn value() -> u8 { 1 }\n")?;
    let scratch = tempfile::tempdir()?;
    let export = scratch.path().join("export.json");
    let summary = serde_json::json!({"count": 1, "covered": 1, "percent": 100.0});
    let summary = serde_json::json!({"lines": summary, "regions": summary,
        "functions": summary, "branches": {"count": 0, "covered": 0}});
    let file = project.path().canonicalize()?.join("src/lib.rs");
    let document = serde_json::json!({"data": [{"totals": summary, "files": [
        {"filename": file, "segments": [], "summary": summary}]}]});
    std::fs::write(&export, document.to_string())?;
    let export = export.to_string_lossy().into_owned();
    let history = scratch.path().join("history/runs.db");
    std::fs::create_dir_all(scratch.path().join("history"))?;
    let run = |args: &[&str]| coverage(&project, &history, args, &export);

    assert_eq!(run(&[])?, "cleaned", "no build yet");
    assert_eq!(run(&[])?, "kept");
    assert_eq!(run(&["--no-reuse"])?, "cleaned");
    assert_eq!(run(&[])?, "kept");
    // Another target, as a new integration test file makes one.
    project.write("tests/added.rs", "#[test]\nfn added() {}\n")?;
    assert_eq!(run(&[])?, "cleaned");
    assert_eq!(run(&[])?, "kept");
    // An executable written by another build is not this run's.
    let deps = project.join("target/llvm-cov-target/debug/deps");
    std::fs::create_dir_all(&deps)?;
    std::fs::write(deps.join("stranger-0123"), "")?;
    assert_eq!(run(&[])?, "cleaned");
    assert_eq!(run(&[])?, "kept");
    // A run that did not complete leaves nothing to keep.
    let failed = fake::faked(
        &project,
        &history,
        &["measure", "coverage"],
        NO_TRIGGER,
        &[("FAKE_COVERAGE", "fail")],
    )?;
    failed.succeeded()?;
    assert_eq!(run(&[])?, "cleaned");
    // A manifest change.
    let manifest = project.read("Cargo.toml")?;
    project.write("Cargo.toml", &format!("{manifest}[features]\nextra = []\n"))?;
    assert_eq!(run(&[])?, "cleaned");
    Ok(())
}
