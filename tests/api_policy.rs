//! Stable API rules through real producer -> policy -> SARIF flows.
#[path = "support/report.rs"]
mod report;
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const DOCS: &str = "rust.api.public-docs";
const DEBUG: &str = "rust.api.public-debug";
const SELF_USE: &str = "rust.api.must-use-self";
const GLOB: &str = "rust.imports.wildcard";
const REPAIRED: &str = "//! Crate contract.\n/// A token.\n#[derive(Debug)] pub struct Token;\n";

fn fixture(source: &str, profile: Option<&str>, rules: &[&str]) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='api-policy-fixture'\nversion='0.0.0'\nedition='2024'\n[workspace]\n",
    )?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    configure(root.path(), profile, rules, "error", "")?;
    format(root.path())?;
    Ok(root)
}
fn configure(
    root: &Path,
    profile: Option<&str>,
    rules: &[&str],
    level: &str,
    extra: &str,
) -> Result<()> {
    let profile = profile
        .map(|id| format!("lint_profile={id:?}\n"))
        .unwrap_or_default();
    let rules = rules
        .iter()
        .map(|id| format!("[policy.rules.{id:?}]\nlevel={level:?}\nmax=0\n"))
        .collect::<String>();
    fs::write(
        root.join("rqlens.toml"),
        format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[verification]\ntimeout_seconds=30\n{profile}{rules}{extra}"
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
fn invoke(root: &Path, args: &[&str], success: bool) -> Result<()> {
    invoke_environment(root, args, success, &[])
}
fn invoke_environment(
    root: &Path,
    args: &[&str],
    success: bool,
    environment: &[(&str, &std::ffi::OsStr)],
) -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .envs(environment.iter().copied())
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .output()?;
    report::keep(&root.join("analysis"), args, &output.stdout);
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    Ok(())
}
fn read(root: &Path, file: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
}
fn evaluation<'a>(policy: &'a Value, rule: &str) -> Result<&'a Value> {
    policy["policy_rule_evaluations"]
        .as_array()
        .context("evaluations")?
        .iter()
        .find(|row| row["rule_id"] == rule)
        .context("rule evaluation")
}
fn finding_count(policy: &Value, rule: &str) -> usize {
    policy["api_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["rule_id"] == rule)
        .count()
}
fn assert_projection(root: &Path, policy: &Value, rule: &str) -> Result<()> {
    invoke(root, &["sarif"], true)?;
    let sarif = read(root, "rqlens.sarif")?;
    let results = sarif["runs"][0]["results"]
        .as_array()
        .context("SARIF results")?;
    let findings = policy["api_findings"].as_array().context("API findings")?;
    let projected = results
        .iter()
        .filter(|row| row["ruleId"] == rule)
        .collect::<Vec<_>>();
    let expected = findings
        .iter()
        .filter(|row| row["rule_id"] == rule)
        .collect::<Vec<_>>();
    assert_eq!(projected.len(), expected.len());
    for finding in expected {
        assert!(
            projected
                .iter()
                .any(|row| row["properties"]["rqlens_finding"] == *finding)
        );
    }
    Ok(())
}

#[test]
fn native_documentation_counts_files_not_missing_items_and_projects_identically() -> Result<()> {
    let root = fixture(
        "#![recursion_limit=\"256\"]\npub struct S { pub field: u8 } impl S { pub fn answer(&self) -> u8 { self.field } }",
        None,
        &[DOCS],
    )?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    let api = read(root.path(), "api_health.json")?;
    let finding = &api["records"][0]["findings"][0];
    assert_eq!(finding["missing_public_item_count"], 3);
    assert_eq!(finding["missing_crate_documentation"], true);
    assert!(finding.get("line").is_none());
    invoke(root.path(), &["check"], false)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 1);
    assert_eq!(evaluation(&policy, DOCS)?["status"], "exceeded");
    assert_eq!(finding_count(&policy, DOCS), 1);
    assert_projection(root.path(), &policy, DOCS)?;
    let sarif = read(root.path(), "rqlens.sarif")?;
    let row = sarif["runs"][0]["results"]
        .as_array()
        .context("results")?
        .iter()
        .find(|row| row["ruleId"] == DOCS)
        .context("doc result")?;
    assert!(
        row["locations"][0]["physicalLocation"]
            .get("region")
            .is_none()
    );
    Ok(())
}

fn custom_root_fixture() -> Result<tempfile::TempDir> {
    let root = fixture("", None, &[DOCS])?;
    fs::rename(
        root.path().join("src/lib.rs"),
        root.path().join("src/entry.rs"),
    )?;
    let manifest = root.path().join("Cargo.toml");
    let mut contents = fs::read_to_string(&manifest)?;
    contents.push_str("[lib]\npath='src/entry.rs'\n");
    fs::write(manifest, contents)?;
    fs::write(
        root.path().join("src/entry.rs"),
        "#![recursion_limit=\"128\"]\n/// Namespace.\npub mod visible; #[doc(hidden)] pub mod hidden; #[cfg(test)] mod support;",
    )?;
    fs::write(
        root.path().join("src/visible.rs"),
        "/// A record.\npub struct Visible { /// A field.\npub field: u8 }",
    )?;
    fs::write(
        root.path().join("src/hidden.rs"),
        "pub struct Hidden; pub mod child;",
    )?;
    fs::create_dir(root.path().join("src/hidden"))?;
    fs::write(
        root.path().join("src/hidden/child.rs"),
        "generated_hidden!(); pub fn hidden() {}",
    )?;
    fs::write(
        root.path().join("src/support.rs"),
        "generated_test_api!(); pub struct Missing;",
    )?;
    Ok(root)
}

#[test]
fn native_documentation_repairs_hidden_test_and_custom_roots() -> Result<()> {
    let root = custom_root_fixture()?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], false)?;
    let before = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&before, DOCS)?["observed"], 1);
    let source = root.path().join("src/entry.rs");
    fs::write(
        &source,
        format!(
            "#![doc = \"Crate contract.\"]\n{}",
            fs::read_to_string(&source)?
        ),
    )?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], true)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 0);
    assert_eq!(evaluation(&policy, DOCS)?["evaluation_complete"], true);
    let api = read(root.path(), "api_health.json")?;
    assert_eq!(api["measurement_confidence"]["partial"], true);
    let files = api["api_policy_coverage"]["files"]
        .as_array()
        .context("file coverage")?;
    for path in ["src/hidden.rs", "src/hidden/child.rs", "src/support.rs"] {
        assert!(
            files
                .iter()
                .any(|file| file["path"] == path && file["status"] == "out-of-scope"),
            "{path}: {files:?}"
        );
    }
    assert_projection(root.path(), &policy, DOCS)?;
    Ok(())
}

#[test]
fn a_shared_library_example_root_keeps_its_production_documentation_obligation() -> Result<()> {
    let root = fixture(
        "//! Shared crate.\npub struct Missing; pub fn main() {}",
        None,
        &[DOCS],
    )?;
    let manifest = root.path().join("Cargo.toml");
    let mut contents = fs::read_to_string(&manifest)?;
    contents.push_str("[lib]\nname='zzz_library'\npath='src/lib.rs'\n[[example]]\nname='aaa_example'\npath='src/lib.rs'\n");
    fs::write(manifest, contents)?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], false)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 1);
    let api = read(root.path(), "api_health.json")?;
    let coverage = &api["api_policy_coverage"]["files"][0];
    assert_eq!(coverage["status"], "complete");
    assert_eq!(coverage["test_scope"], false);
    assert_eq!(coverage["cargo_roots"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn native_unknown_missing_stale_and_disabled_evidence_never_becomes_zero() -> Result<()> {
    let root = fixture(
        "//! Crate.\n#[doc=include_str!(\"guide.md\")] pub struct Unknown;",
        None,
        &[DOCS],
    )?;
    invoke(root.path(), &["check"], false)?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], false)?;
    assert!(evaluation(&read(root.path(), "policy_report.json")?, DOCS)?["observed"].is_null());
    fs::write(
        root.path().join("src/lib.rs"),
        "//! Crate.\n/// A record.\npub struct Known;",
    )?;
    invoke(root.path(), &["check"], false)?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], true)?;
    let path = root.path().join("analysis/api_health.json");
    let mut api = read(root.path(), "api_health.json")?;
    api.as_object_mut()
        .context("artifact")?
        .remove("api_policy_coverage");
    fs::write(path, serde_json::to_vec(&api)?)?;
    invoke(root.path(), &["check"], false)?;
    assert!(evaluation(&read(root.path(), "policy_report.json")?, DOCS)?["observed"].is_null());
    configure(root.path(), None, &[DOCS], "off", "")?;
    invoke(root.path(), &["check"], true)?;
    assert_eq!(
        evaluation(&read(root.path(), "policy_report.json")?, DOCS)?["status"],
        "disabled"
    );
    Ok(())
}

#[test]
fn native_waivers_and_path_exclusions_are_preserved_in_sarif_and_policy() -> Result<()> {
    let root = fixture("pub struct Missing;", None, &[DOCS])?;
    configure(
        root.path(),
        None,
        &[DOCS],
        "error",
        "[[policy.waivers]]\nrule_id='rust.api.public-docs'\npath='src/lib.rs'\nowner='api-team'\nreason='tracked documentation decision'\nexpires='2099-01-01'\n",
    )?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], true)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 0);
    assert_eq!(policy["waived_findings"].as_array().map(Vec::len), Some(1));
    invoke(root.path(), &["sarif"], true)?;
    let sarif = read(root.path(), "rqlens.sarif")?;
    assert_eq!(
        sarif["runs"][0]["results"][0]["suppressions"][0]["status"],
        "accepted"
    );
    configure(
        root.path(),
        None,
        &[DOCS],
        "error",
        "exclude_paths=['src/lib.rs']\n",
    )?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], true)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DOCS)?["excluded"], 1);
    assert_projection(root.path(), &policy, DOCS)?;
    Ok(())
}

#[test]
fn profile_positives_retain_original_identity_and_failed_execution_abstains() -> Result<()> {
    let root = fixture(
        "//! Crate.\n/// A token.\npub struct Token; impl Token { /// Return the unchanged token.\npub fn unchanged(self) -> Self { self } }",
        Some("library-v1"),
        &[DEBUG, SELF_USE],
    )?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    let policy = read(root.path(), "policy_report.json")?;
    for rule in [DEBUG, SELF_USE] {
        assert!(finding_count(&policy, rule) > 0, "{rule}: {policy}");
        let evaluation = evaluation(&policy, rule)?;
        assert_eq!(evaluation["status"], "incomplete");
        assert!(evaluation["observed"].is_null());
        assert!(evaluation["observed_findings"].as_u64().unwrap_or(0) > 0);
        assert_projection(root.path(), &policy, rule)?;
    }
    for finding in policy["api_findings"].as_array().context("findings")? {
        assert!(
            finding["original_diagnostic_id"]
                .as_str()
                .context("original id")?
                .starts_with("rqlens:diagnostic:")
        );
        assert_eq!(finding["original_diagnostic"]["code"], finding["code"]);
        assert_eq!(
            finding["profile_evidence"]["selection"]["scope"]["target_selection"],
            "libraries"
        );
        assert_eq!(finding["package_name"], "api-policy-fixture");
    }
    Ok(())
}

const MANUAL_DEBUG: &str = "//! Crate contract.\n/// A token with compiler-resolved manual Debug.\npub struct Token; impl std::fmt::Debug for Token { fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { formatter.write_str(\"Token\") } }";

const GLOB_EXCEPTIONS: &str = r#"
//! Crate.
pub mod values { pub const VALUE: u8 = 1; }
pub mod exports { pub use crate::values::*; }
pub mod prelude { pub struct Token; }
pub mod consumer { use crate::prelude::*; pub fn consume(_: Token) {} }
pub enum Mode { A, B }
#[must_use] pub fn mode_value(mode: Mode) -> u8 { use Mode::*; match mode { A => 1, B => 2 } }
#[must_use] pub fn value() -> u8 { values::VALUE }
#[cfg(test)] mod tests { use super::*; #[test] fn works() { assert_eq!(value(), 1); } }
"#;

#[test]
fn profile_repair_and_glob_exceptions_have_real_complete_negatives() -> Result<()> {
    let root = fixture(
        MANUAL_DEBUG,
        Some("library-v1"),
        &[DEBUG, SELF_USE, "rust.api.must-use-candidate"],
    )?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    let policy = read(root.path(), "policy_report.json")?;
    for rule in [DEBUG, SELF_USE, "rust.api.must-use-candidate"] {
        assert_eq!(evaluation(&policy, rule)?["observed"], 0);
    }
    configure(root.path(), Some("google-v1"), &[GLOB], "error", "")?;
    fs::write(
        root.path().join("src/lib.rs"),
        "pub mod values { pub const VALUE: u8 = 1; } use values::*; #[must_use] pub fn value() -> u8 { VALUE }",
    )?;
    format(root.path())?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    assert!(finding_count(&read(root.path(), "policy_report.json")?, GLOB) > 0);
    fs::write(root.path().join("src/lib.rs"), GLOB_EXCEPTIONS)?;
    format(root.path())?;
    invoke(root.path(), &["enforce", "--practices-only"], true)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, GLOB)?["observed"], 0);
    assert_projection(root.path(), &policy, GLOB)?;
    Ok(())
}

#[test]
fn profile_missing_disabled_and_failed_compile_cannot_establish_absence() -> Result<()> {
    let root = fixture(REPAIRED, None, &[DEBUG])?;
    invoke(root.path(), &["check"], false)?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    configure(root.path(), Some("application-v1"), &[DEBUG], "error", "")?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    assert!(
        evaluation(&read(root.path(), "policy_report.json")?, DEBUG)?["reason"]
            .as_str()
            .context("reason")?
            .contains("not enabled")
    );
    configure(root.path(), Some("library-v1"), &[DEBUG], "error", "")?;
    fs::write(
        root.path().join("src/lib.rs"),
        format!("{REPAIRED}\nfn broken() {{ let _value: u8 = \"wrong\"; }}"),
    )?;
    format(root.path())?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DEBUG)?["status"], "incomplete");
    assert!(evaluation(&policy, DEBUG)?["observed"].is_null());
    assert_eq!(finding_count(&policy, DEBUG), 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn unavailable_profile_backend_never_establishes_a_stable_api_zero() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture(REPAIRED, Some("library-v1"), &[DEBUG])?;
    let bin = root.path().join("tools");
    fs::create_dir(&bin)?;
    let driver = bin.join("clippy-driver");
    fs::write(&driver, "#!/bin/sh\nexit 127\n")?;
    fs::set_permissions(driver, fs::Permissions::from_mode(0o755))?;
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").context("PATH")?,
    )))?;
    let environment = [("PATH", path.as_os_str())];
    invoke_environment(root.path(), &["verify"], true, &environment)?;
    invoke_environment(root.path(), &["check"], false, &environment)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DEBUG)?["status"], "incomplete");
    assert!(evaluation(&policy, DEBUG)?["observed"].is_null());
    assert_eq!(finding_count(&policy, DEBUG), 0);
    Ok(())
}

fn unsupported_profile(mut practices: Value, mutation: &str) -> Result<Value> {
    let check = practices["data"]["checks"]
        .as_array_mut()
        .context("checks")?
        .iter_mut()
        .find(|check| check["rule_id"] == "rust.official.clippy-profile")
        .context("profile check")?;
    match mutation {
        "unknown-version" => {
            check["lint_profile"]["backend"]["versions"]["clippy_driver"]["stdout_tail"] =
                Value::from("clippy unknown");
        }
        "untested-version" => {
            for name in ["clippy_driver", "cargo_clippy"] {
                check["lint_profile"]["backend"]["versions"][name]["stdout_tail"] =
                    Value::from("clippy 0.1.96");
            }
            check["lint_profile"]["backend"]["versions"]["rustc"]["stdout_tail"] =
                Value::from("rustc 1.96.0");
        }
        _ => {
            check
                .as_object_mut()
                .context("check")?
                .remove("api_rule_capabilities");
        }
    }
    Ok(practices)
}

#[test]
fn missing_capability_and_arbitrary_compiler_ids_do_not_gain_negative_coverage() -> Result<()> {
    let root = fixture(
        REPAIRED,
        Some("library-v1"),
        &[DEBUG, "rust.compiler.missing-debug-implementations"],
    )?;
    invoke(root.path(), &["verify"], true)?;
    invoke(root.path(), &["check"], false)?;
    let policy = read(root.path(), "policy_report.json")?;
    assert_eq!(evaluation(&policy, DEBUG)?["status"], "passed");
    assert_eq!(
        evaluation(&policy, "rust.compiler.missing-debug-implementations")?["status"],
        "incomplete"
    );
    let original = read(root.path(), "rust_practices.json")?;
    for mutation in ["unknown-version", "untested-version", "missing-capability"] {
        let practices = unsupported_profile(original.clone(), mutation)?;
        fs::write(
            root.path().join("analysis/rust_practices.json"),
            serde_json::to_vec(&practices)?,
        )?;
        invoke(root.path(), &["check"], false)?;
        assert_eq!(
            evaluation(&read(root.path(), "policy_report.json")?, DEBUG)?["status"],
            "incomplete"
        );
    }
    Ok(())
}

fn custom_api_fixture(source: &str) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("api"))?;
    fs::write(root.path().join("api/entry.rs"), source)?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='api-policy-contract'\nversion='0.0.0'\nedition='2024'\n[lib]\npath='api/entry.rs'\n[workspace]\n",
    )?;
    fs::write(
        root.path().join("rqlens.toml"),
        format!(
            "source_roots=['api']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[policy.rules.\"{DOCS}\"]\nlevel='error'\nmax=0\n"
        ),
    )?;
    Ok(root)
}

#[test]
fn shared_source_cannot_be_excluded_by_only_one_hidden_or_test_mount() -> Result<()> {
    for excluded_mount in ["#[doc(hidden)]", "#[cfg(test)]"] {
        let root = custom_api_fixture(&format!(
            "//! Public crate.\n{excluded_mount}\n#[path=\"shared.rs\"]\nmod excluded;\n/// Visible production API.\n#[path=\"shared.rs\"]\npub mod exposed;\n"
        ))?;
        fs::write(
            root.path().join("api/shared.rs"),
            "pub fn undocumented() {}\n",
        )?;
        invoke(root.path(), &["measure", "api-health"], true)?;
        invoke(root.path(), &["check"], false)?;
        let report = read(root.path(), "policy_report.json")?;
        let evaluated = evaluation(&report, DOCS)?;
        assert!(
            matches!(
                evaluated["status"].as_str(),
                Some("incomplete" | "exceeded")
            ),
            "one excluded mount cannot hide the same file's production obligation: {evaluated}"
        );
    }
    Ok(())
}

#[test]
fn incomplete_manifest_target_fallback_cannot_certify_a_custom_crate_root() -> Result<()> {
    let root = custom_api_fixture(
        "/// A documented item, but the actual crate root has no docs.\npub fn known() {}\n",
    )?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/main.rs"), "fn main() {}\n")?;
    let manifest = root.path().join("Cargo.toml");
    let original = fs::read_to_string(&manifest)?;
    fs::write(
        manifest,
        format!("{original}\n[dependencies]\nunavailable={{path='absent-dependency'}}\n"),
    )?;
    invoke(root.path(), &["measure", "api-health"], true)?;
    invoke(root.path(), &["check"], false)?;
    let report = read(root.path(), "policy_report.json")?;
    let evaluated = evaluation(&report, DOCS)?;
    assert_eq!(
        evaluated["status"], "incomplete",
        "partial manifest target discovery must not misclassify the custom root as an ordinary documented module"
    );
    assert_eq!(evaluated["observed"], Value::Null);
    Ok(())
}
