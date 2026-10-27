//! Independent real-CLI contracts for curated lint selection and enforcement.
use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;

const PLAIN: &str = "//! Profile fixture.\n/// A public token.\npub struct Token;\n";
const DEBUG: &str =
    "//! Profile fixture.\n/// A public token.\n#[derive(Debug)]\npub struct Token;\n";

fn fixture(source: &str, profile: Option<&str>) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = 'profile-contract'\nversion = '0.0.0'\nedition = '2024'\n[workspace]\n",
    )?;
    let selection = profile.map_or(String::new(), |id| format!("lint_profile = {id:?}\n"));
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots = ['src']\noutput_dir = 'analysis'\n[rust]\nidentity_resolution = 'disabled'\n[verification]\ntimeout_seconds = 30\n{selection}"
        ),
    )?;
    Ok(root)
}

fn invoke(root: &Path, args: &[&str], expected: bool) -> Result<()> {
    invoke_with_home(root, args, expected, None)
}

fn invoke_with_home(root: &Path, args: &[&str], expected: bool, home: Option<&Path>) -> Result<()> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    if let Some(home) = home {
        command.env("CARGO_HOME", home);
    }
    let output = command
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()?;
    assert_eq!(
        output.status.success(),
        expected,
        "{args:?}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn checks(root: &Path) -> Result<Vec<Value>> {
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("analysis/rust_practices.json"))?)?;
    Ok(report["data"]["checks"]
        .as_array()
        .context("practice checks")?
        .clone())
}

#[test]
fn library_profile_adds_debug_obligations_without_changing_baseline_or_application() -> Result<()> {
    for profile in [None, Some("application-v1"), Some("library-v1")] {
        let root = fixture(PLAIN, profile)?;
        invoke(root.path(), &["verify"], true)?;
        let rows = checks(root.path())?;
        let baseline = rows
            .iter()
            .find(|row| row["rule_id"] == "rust.official.clippy")
            .context("baseline Clippy")?;
        assert_eq!(baseline["status"], "passed");
        if let Some(id) = profile {
            let selected = rows
                .iter()
                .find(|row| row["rule_id"] == "rust.official.clippy-profile")
                .context("executed profile check")?;
            let evidence = &selected["lint_profile"];
            assert_eq!(evidence["identity"]["id"], id);
            assert_eq!(evidence["execution_attempted"], true);
            assert_eq!(evidence["planned_command"], selected["evidence"]["command"]);
            let driver = evidence["backend"]["versions"]["clippy_driver"]["stdout_tail"]
                .as_str()
                .context("Clippy version")?;
            let rustc = evidence["backend"]["versions"]["rustc"]["stdout_tail"]
                .as_str()
                .context("rustc version")?;
            let tested = &evidence["tested_backend"];
            let clippy_release = driver
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ");
            let matches = Some(clippy_release.as_str()) == tested["clippy_version"].as_str()
                && rustc.split_whitespace().nth(1) == tested["rustc_release"].as_str();
            assert_eq!(
                evidence["tested_backend_version_match"], matches,
                "build hashes must not make the tested release appear untested"
            );
        }
        let debug = rows
            .iter()
            .flat_map(|row| row["diagnostics"].as_array().into_iter().flatten())
            .any(|row| row["rule_id"] == "rust.compiler.missing-debug-implementations");
        assert_eq!(debug, profile == Some("library-v1"));
        invoke(
            root.path(),
            &["check", "--fail-on", "practice-failure"],
            profile != Some("library-v1"),
        )?;
    }
    Ok(())
}

#[test]
fn library_profile_does_not_apply_library_only_obligations_to_binary_targets() -> Result<()> {
    let root = fixture(DEBUG, Some("library-v1"))?;
    fs::write(
        root.path().join("src/main.rs"),
        "pub struct ApplicationToken;\n\nfn main() {}\n",
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    Ok(())
}

#[test]
fn a_reasoned_local_lint_exception_remains_a_visible_not_forbidden_choice() -> Result<()> {
    let root = fixture(
        "//! Profile fixture.\n/// An opaque application-specific token.\n#[allow(missing_debug_implementations, reason = \"intentionally opaque token\")]\npub struct Token;\n",
        Some("library-v1"),
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    let rows = checks(root.path())?;
    let serialized = serde_json::to_string(&rows)?;
    assert!(
        serialized.contains("intentionally opaque token"),
        "the authored exception must not be invisible in profile evidence"
    );
    Ok(())
}

#[test]
fn changed_cargo_home_configuration_invalidates_selected_profile_evidence() -> Result<()> {
    let root = fixture(DEBUG, Some("library-v1"))?;
    let home = tempfile::tempdir()?;
    invoke_with_home(root.path(), &["verify"], true, Some(home.path()))?;
    invoke_with_home(
        root.path(),
        &["check", "--fail-on", "practice-failure"],
        true,
        Some(home.path()),
    )?;
    fs::write(
        home.path().join("config.toml"),
        "[build]\nrustflags = ['--cfg', 'changed_profile_context']\n",
    )?;
    invoke_with_home(
        root.path(),
        &["check", "--fail-on", "practice-failure"],
        false,
        Some(home.path()),
    )?;
    Ok(())
}

#[test]
fn an_unknown_profile_cannot_be_ignored_as_a_clean_default() -> Result<()> {
    let root = fixture(DEBUG, Some("not-a-real-profile-v999"))?;
    invoke(root.path(), &["verify"], false)?;
    assert!(!root.path().join("analysis/rust_practices.json").exists());
    Ok(())
}
