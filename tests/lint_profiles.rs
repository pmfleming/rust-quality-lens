//! Executed, isolated Cargo contracts for opt-in curated lint profiles.
use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn fixture(source: &str, profile: Option<&str>) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='lint-profile-fixture'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    config(root.path(), profile)?;
    format(root.path())?;
    Ok(root)
}
fn config(root: &Path, profile: Option<&str>) -> Result<()> {
    let selection = profile
        .map(|id| format!("lint_profile = {id:?}\n"))
        .unwrap_or_default();
    fs::write(
        root.join("rqlens.toml"),
        format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[verification]\ntimeout_seconds=30\n{selection}"
        ),
    )?;
    Ok(())
}
fn format(root: &Path) -> Result<()> {
    let output = Command::new("cargo")
        .args(["fmt", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
fn invoke(
    root: &Path,
    arguments: &[&str],
    success: bool,
    path: Option<&std::ffi::OsStr>,
) -> Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command
        .args(arguments)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let output = command.output()?;
    assert_eq!(
        output.status.success(),
        success,
        "{arguments:?}: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
fn practices(root: &Path) -> Result<Value> {
    let document: Value =
        serde_json::from_slice(&fs::read(root.join("analysis/rust_practices.json"))?)?;
    Ok(document["data"].clone())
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

#[test]
fn absent_profile_preserves_baseline_commands_and_does_not_enable_api_lints() -> Result<()> {
    let root = fixture(
        "pub struct Widget; impl Widget { pub fn read(&self) -> u8 { 42 } }",
        None,
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    let report = practices(root.path())?;
    assert!(report["lint_profile"].is_null());
    assert!(selected(&report).is_err());
    assert_eq!(
        check(&report, "rust.official.clippy")?["evidence"]["command"],
        serde_json::json!([
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--message-format=json",
            "--",
            "-D",
            "warnings"
        ])
    );
    Ok(())
}

fn library_fixture() -> Result<tempfile::TempDir> {
    let root = fixture(
        "pub struct Widget; impl Widget { pub fn read(&self) -> u8 { 42 } pub fn reset(&self) -> Self { Self } pub fn try_read(&self) -> Result<u8, std::io::Error> { Ok(42) } }",
        Some("library-v1"),
    )?;
    fs::create_dir(root.path().join("src/bin"))?;
    fs::write(
        root.path().join("src/bin/client.rs"),
        "pub struct Internal; fn main() { let _ = Internal; }",
    )?;
    format(root.path())?;
    Ok(root)
}

#[test]
fn library_profile_executes_public_debug_and_result_use_checks_on_libraries_only() -> Result<()> {
    let root = library_fixture()?;
    invoke(root.path(), &["enforce", "--practices-only"], false, None)?;
    let failed = practices(root.path())?;
    assert_eq!(check(&failed, "rust.official.clippy")?["status"], "passed");
    let profile = selected(&failed)?;
    assert_eq!(profile["status"], "failed");
    let diagnostics = profile["diagnostics"]
        .as_array()
        .context("selected diagnostics")?;
    for code in [
        "missing_debug_implementations",
        "clippy::must_use_candidate",
        "clippy::missing_errors_doc",
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["code"] == code),
            "missing {code}: {diagnostics:?}"
        );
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
    config(root.path(), Some("application-v1"))?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    assert_eq!(selected(&practices(root.path())?)?["status"], "passed");

    fs::write(
        root.path().join("src/lib.rs"),
        "#[derive(Debug)] pub struct Widget; impl Widget { #[must_use] pub fn read(&self) -> u8 { 42 } #[must_use] pub fn reset(&self) -> Self { Self } /// # Errors\n/// This implementation always succeeds.\npub fn try_read(&self) -> Result<u8, std::io::Error> { Ok(42) } }",
    )?;
    format(root.path())?;
    config(root.path(), Some("library-v1"))?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    let passed = practices(root.path())?;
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
    invoke(root.path(), &["enforce", "--practices-only"], false, None)?;
    assert_eq!(selected(&practices(root.path())?)?["status"], "failed");
    fs::write(
        root.path().join("src/lib.rs"),
        "#[allow(clippy::dbg_macro, reason = \"interactive diagnostic API\")] pub fn diagnostic(value: u8) -> u8 { dbg!(value) } #[expect(clippy::dbg_macro, reason = \"intentional probe\")] pub fn probe(value: u8) -> u8 { dbg!(value) } #[cfg_attr(any(), allow(clippy::todo, reason = \"inactive observation\"))] pub fn no_placeholder() {}",
    )?;
    format(root.path())?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    let report = practices(root.path())?;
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
    invoke(root.path(), &["enforce", "--practices-only"], false, None)?;
    let failed = practices(root.path())?;
    assert!(
        selected(&failed)?["diagnostics"]
            .as_array()
            .context("diagnostics")?
            .iter()
            .any(|diagnostic| diagnostic["code"] == "clippy::wildcard_imports")
    );
    let source = fs::read_to_string(root.path().join("src/lib.rs"))?
        .replace("use values::*;", "use values::VALUE;");
    fs::write(root.path().join("src/lib.rs"), source)?;
    format(root.path())?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    assert_eq!(selected(&practices(root.path())?)?["status"], "passed");
    Ok(())
}

#[test]
fn effective_scope_distinguishes_ignored_options_from_configured_options() -> Result<()> {
    let root = fixture("pub fn clean() {}", Some("application-v1"))?;
    let path = root.path().join("rqlens.toml");
    let mut contents = fs::read_to_string(&path)?;
    contents.push_str("workspace=false\nall_features=true\nno_default_features=true\nfeatures=['not-a-feature']\nexclude=['not-a-package']\n");
    fs::write(path, contents)?;
    invoke(root.path(), &["enforce", "--practices-only"], true, None)?;
    let report = practices(root.path())?;
    let selection = &selected(&report)?["lint_profile"];
    let scope = &selection["scope"];
    assert_eq!(scope["features"], serde_json::json!([]));
    assert_eq!(scope["excluded_packages"], serde_json::json!([]));
    assert_eq!(scope["no_default_features"], false);
    assert_eq!(
        scope["configured_feature_and_exclude_options"]["features"],
        serde_json::json!(["not-a-feature"])
    );
    let command = selection["planned_command"].as_array().context("command")?;
    assert!(command.contains(&Value::from("--all-features")));
    for ignored in [
        "--features",
        "--no-default-features",
        "--exclude",
        "--workspace",
    ] {
        assert!(!command.contains(&Value::from(ignored)), "{ignored}");
    }
    Ok(())
}

#[test]
fn application_only_package_cannot_silently_pass_library_target_selection() -> Result<()> {
    let root = fixture("pub fn unused_library() {}", Some("library-v1"))?;
    fs::remove_file(root.path().join("src/lib.rs"))?;
    fs::write(root.path().join("src/main.rs"), "fn main() {}\n")?;
    invoke(root.path(), &["enforce", "--practices-only"], false, None)?;
    let report = practices(root.path())?;
    assert_eq!(selected(&report)?["status"], "failed");
    assert_eq!(
        selected(&report)?["lint_profile"]["execution_attempted"],
        true
    );
    Ok(())
}

#[test]
fn registry_inspection_and_config_schema_are_consistent_and_unknown_ids_fail() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .arg("lint-profiles")
        .output()?;
    assert!(output.status.success());
    let registry: Value = serde_json::from_slice(&output.stdout)?;
    let ids = registry["registry"]["profiles"]
        .as_array()
        .context("profiles")?
        .iter()
        .map(|profile| profile["id"].clone())
        .collect::<Vec<_>>();
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .arg("config-schema")
        .output()?;
    assert!(output.status.success());
    let schema: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        schema["properties"]["verification"]["properties"]["lint_profile"]["enum"],
        Value::from(ids)
    );
    let root = fixture("pub fn clean() {}", Some("imaginary-v1"))?;
    let output = invoke(root.path(), &["verify"], false, None)?;
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown verification.lint_profile"));
    assert!(!root.path().join("analysis/rust_practices.json").exists());
    Ok(())
}

#[cfg(unix)]
fn backend_shim(root: &Path, inventory: &str, unknown_version: bool) -> Result<std::ffi::OsString> {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("tools");
    fs::create_dir(&bin)?;
    let version = Command::new("clippy-driver").arg("--version").output()?;
    assert!(version.status.success());
    let version = if unknown_version {
        "clippy unknown".to_owned()
    } else {
        String::from_utf8(version.stdout)?.trim().to_owned()
    };
    let shim = bin.join("clippy-driver");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '%s\\n' {version:?}; else {inventory}; fi\n"
        ),
    )?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755))?;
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
        let path = backend_shim(root.path(), inventory, unknown_version)?;
        invoke(
            root.path(),
            &["enforce", "--practices-only"],
            false,
            Some(&path),
        )?;
        let report = practices(root.path())?;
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
