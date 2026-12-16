//! Executed, isolated Cargo contracts for opt-in curated lint profiles.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use project::Project;
use serde_json::Value;
use std::process::Output;

fn fixture(source: &str, profile: Option<&str>) -> Result<Project> {
    let root = Project::library("lint-profile-fixture", source)?;
    config(&root, profile)?;
    project::cargo_fmt(root.path())?;
    Ok(root)
}
fn config(root: &Project, profile: Option<&str>) -> Result<()> {
    let selection = profile
        .map(|id| format!("lint_profile = {id:?}\n"))
        .unwrap_or_default();
    root.write(
        "rqlens.toml",
        &format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[verification]\ntimeout_seconds=30\n{selection}"
        ),
    )?;
    Ok(())
}
/// Rewrites `src/lib.rs` as `source`, formatted.
fn rewrite(root: &Project, source: &str) -> Result<()> {
    root.write("src/lib.rs", source)?;
    project::cargo_fmt(root.path())
}
fn invoke(
    root: &Project,
    arguments: &[&str],
    success: bool,
    environment: &[(&str, &std::ffi::OsStr)],
) -> Result<Output> {
    let mut command = root.command(arguments);
    command
        .envs(environment.iter().copied())
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    project::expect(&mut command, success)
}
/// `enforce --practices-only`, which must pass or fail as `passes` says;
/// the practice evidence it left.
fn enforce(root: &Project, passes: bool) -> Result<Value> {
    invoke(root, &["enforce", "--practices-only"], passes, &[])?;
    evidence::practices(&root.config_path())
}
fn check<'a>(report: &'a Value, rule: &str) -> Result<&'a Value> {
    report["checks"]
        .as_array()
        .context("practice checks")?
        .iter()
        .find(|check| check["rule_id"] == rule)
        .context("requested practice check")
}
fn selected(report: &Value) -> Result<&Value> {
    check(report, "rust.official.clippy-profile")
}
/// Whether the selected profile reported a diagnostic with `code`.
fn diagnosed(report: &Value, code: &str) -> Result<bool> {
    let diagnostics = selected(report)?["diagnostics"].as_array();
    let diagnostics = diagnostics.context("selected diagnostics")?;
    Ok(diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] == code))
}

fn library_fixture() -> Result<Project> {
    let root = fixture(
        "pub struct Widget; impl Widget { pub fn read(&self) -> u8 { 42 } pub fn reset(&self) -> Self { Self } pub fn try_read(&self) -> Result<u8, std::io::Error> { Ok(42) } }",
        Some("library-v1"),
    )?;
    root.write(
        "src/bin/client.rs",
        "pub struct Internal; fn main() { let _ = Internal; }",
    )?;
    project::cargo_fmt(root.path())?;
    Ok(root)
}

#[test]
fn library_profile_executes_public_debug_and_result_use_checks_on_libraries_only() -> Result<()> {
    let root = library_fixture()?;
    let failed = enforce(&root, false)?;
    assert_eq!(check(&failed, "rust.official.clippy")?["status"], "passed");
    let profile = selected(&failed)?;
    assert_eq!(profile["status"], "failed");
    for code in [
        "missing_debug_implementations",
        "clippy::must_use_candidate",
        "clippy::missing_errors_doc",
    ] {
        assert!(diagnosed(&failed, code)?, "missing {code}: {profile}");
    }
    let selection = &profile["lint_profile"];
    assert_eq!(selection["identity"]["id"], "library-v1");
    assert_eq!(selection["identity"]["version"], 1);
    assert_eq!(selection["scope"]["target_selection"], "libraries");
    assert_eq!(selection["scope"]["all_targets"], false);
    let command = profile["evidence"]["command"]
        .as_array()
        .context("selected command")?;
    assert!(command.contains(&Value::from("--lib")));
    assert!(!command.contains(&Value::from("--all-targets")));
    assert_eq!(selection["execution_attempted"], true);
    assert!(
        selection["backend"]["versions"]["clippy_driver"]["stdout_tail"]
            .as_str()
            .context("version")?
            .contains("clippy")
    );
    Ok(())
}

#[test]
fn repaired_library_passes_while_application_alternatives_omit_api_obligations() -> Result<()> {
    let root = library_fixture()?;
    // Application alternatives deliberately do not impose exported-library obligations.
    config(&root, Some("application-v1"))?;
    assert_eq!(selected(&enforce(&root, true)?)?["status"], "passed");

    rewrite(
        &root,
        "#[derive(Debug)] pub struct Widget; impl Widget { #[must_use] pub fn read(&self) -> u8 { 42 } #[must_use] pub fn reset(&self) -> Self { Self } /// # Errors\n/// This implementation always succeeds.\npub fn try_read(&self) -> Result<u8, std::io::Error> { Ok(42) } }",
    )?;
    config(&root, Some("library-v1"))?;
    let passed = enforce(&root, true)?;
    assert_eq!(selected(&passed)?["status"], "passed");
    let lints = selected(&passed)?["lint_profile"]["selected_lints"]
        .as_array()
        .context("lint selections")?;
    assert!(
        lints.iter().all(
            |lint| lint["requested_level"] == "warn" && lint["local_override_possible"] == true
        )
    );
    assert!(
        lints
            .iter()
            .any(|lint| lint["name"] == "clippy::new_without_default"
                && lint["default_level_observed"] == "warn")
    );
    Ok(())
}

#[test]
fn application_profile_blocks_dbg_but_records_justified_local_allow_and_expect() -> Result<()> {
    let root = fixture(
        "pub fn diagnostic(value: u8) -> u8 { dbg!(value) }",
        Some("application-v1"),
    )?;
    assert_eq!(selected(&enforce(&root, false)?)?["status"], "failed");
    rewrite(
        &root,
        "#[allow(clippy::dbg_macro, reason = \"interactive diagnostic API\")] pub fn diagnostic(value: u8) -> u8 { dbg!(value) } #[expect(clippy::dbg_macro, reason = \"intentional probe\")] pub fn probe(value: u8) -> u8 { dbg!(value) } #[cfg_attr(any(), allow(clippy::todo, reason = \"inactive observation\"))] pub fn no_placeholder() {}",
    )?;
    let report = enforce(&root, true)?;
    let profile = selected(&report)?;
    assert_eq!(profile["status"], "passed");
    let overrides = &profile["lint_profile"]["local_overrides"];
    assert_eq!(overrides["effective_per_item_levels_known"], false);
    let records = overrides["records"]
        .as_array()
        .context("authored overrides")?;
    for (level, reason) in [
        ("allow", "interactive diagnostic API"),
        ("expect", "intentional probe"),
    ] {
        assert!(records.iter().any(|record| record["level"] == level
            && record["reason"] == reason
            && record["lints"] == serde_json::json!(["clippy::dbg_macro"])));
    }
    assert!(
        records
            .iter()
            .any(|record| record["conditional"] == true
                && record["reason"] == "inactive observation")
    );
    Ok(())
}

#[test]
fn google_profile_uses_finite_import_checks_with_test_super_glob_exception() -> Result<()> {
    let root = fixture(
        "pub mod values { pub const VALUE: u8 = 1; } use values::*; #[must_use] pub fn read() -> u8 { VALUE } #[cfg(test)] mod tests { use super::*; #[test] fn read_works() { assert_eq!(read(), 1); } }",
        Some("google-v1"),
    )?;
    assert!(diagnosed(
        &enforce(&root, false)?,
        "clippy::wildcard_imports"
    )?);
    root.replace("src/lib.rs", "use values::*;", "use values::VALUE;")?;
    project::cargo_fmt(root.path())?;
    assert_eq!(selected(&enforce(&root, true)?)?["status"], "passed");
    Ok(())
}

#[test]
fn registry_inspection_and_config_schema_are_consistent_and_unknown_ids_fail() -> Result<()> {
    let printed = |command: &str| -> Result<Value> {
        let output = project::expect(project::rqlens().arg(command), true)?;
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let registry = printed("lint-profiles")?;
    let ids = registry["registry"]["profiles"]
        .as_array()
        .context("profiles")?
        .iter()
        .map(|profile| profile["id"].clone())
        .collect::<Vec<_>>();
    let schema = printed("config-schema")?;
    assert_eq!(
        schema["properties"]["verification"]["properties"]["lint_profile"]["enum"],
        Value::from(ids)
    );
    let root = fixture("pub fn clean() {}", Some("imaginary-v1"))?;
    let output = invoke(&root, &["verify"], false, &[])?;
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown verification.lint_profile"));
    assert!(!root.join("analysis/lens.db").exists());
    Ok(())
}

#[cfg(unix)]
fn backend_shim(
    root: &Project,
    inventory: &str,
    unknown_version: bool,
) -> Result<std::ffi::OsString> {
    use std::os::unix::fs::PermissionsExt;
    let mut probe = std::process::Command::new("clippy-driver");
    let version = project::expect(probe.arg("--version"), true)?;
    let version = if unknown_version {
        "clippy unknown".to_owned()
    } else {
        String::from_utf8(version.stdout)?.trim().to_owned()
    };
    root.write(
        "tools/clippy-driver",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '%s\\n' {version:?}; else {inventory}; fi\n"
        ),
    )?;
    let bin = root.join("tools");
    std::fs::set_permissions(
        bin.join("clippy-driver"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    Ok(std::env::join_paths(std::iter::once(bin).chain(
        std::env::split_paths(&std::env::var_os("PATH").context("PATH")?),
    ))?)
}

#[cfg(unix)]
#[test]
fn unavailable_or_unsupported_backend_inventory_cannot_be_a_profile_pass() -> Result<()> {
    for (inventory, unknown_version) in [
        ("exit 127", false),
        ("printf 'clippy::dbg-macro allow description\\n'", false),
        (
            "printf 'clippy::dbg-macro allow description\\nclippy::todo allow description\\nclippy::undocumented-unsafe-blocks allow description\\n'",
            true,
        ),
    ] {
        let root = fixture("pub fn clean() {}", Some("application-v1"))?;
        let path = backend_shim(&root, inventory, unknown_version)?;
        invoke(
            &root,
            &["enforce", "--practices-only"],
            false,
            &[("PATH", &path)],
        )?;
        let report = evidence::practices(&root.config_path())?;
        let profile = selected(&report)?;
        assert_eq!(profile["status"], "unavailable");
        assert_eq!(profile["lint_profile"]["execution_attempted"], false);
        assert_eq!(report["measurement_confidence"]["complete"], false);
        assert!(
            profile["evidence"]["reason"]
                .as_str()
                .context("reason")?
                .contains("no selected profile command executed")
        );
    }
    Ok(())
}

#[test]
fn changed_cargo_home_configuration_invalidates_selected_profile_evidence() -> Result<()> {
    let root = fixture(
        "//! Profile fixture.\n/// A public token.\n#[derive(Debug)]\npub struct Token;\n",
        Some("library-v1"),
    )?;
    let home = tempfile::tempdir()?;
    let check = ["check", "--fail-on", "practice-failure"];
    let environment = [("CARGO_HOME", home.path().as_os_str())];
    invoke(&root, &["verify"], true, &environment)?;
    invoke(&root, &check, true, &environment)?;
    std::fs::write(
        home.path().join("config.toml"),
        "[build]\nrustflags = ['--cfg', 'changed_profile_context']\n",
    )?;
    let stale = invoke(&root, &check, false, &environment)?;
    let policy = report::policy(&stale)?;
    assert_eq!(policy["artifact_status"]["practices"]["status"], "stale");
    Ok(())
}
