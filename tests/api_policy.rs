//! Stable API rules through real producer -> policy -> SARIF flows.
#[path = "support/evidence.rs"]
pub mod evidence;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use project::Project;
use report::evaluation;
use serde_json::Value;

const DOCS: &str = "rust.api.public-docs";
const DEBUG: &str = "rust.api.public-debug";
const SELF_USE: &str = "rust.api.must-use-self";
const GLOB: &str = "rust.imports.wildcard";
const REPAIRED: &str = "//! Crate contract.\n/// A token.\n#[derive(Debug)] pub struct Token;\n";

fn fixture(source: &str, profile: Option<&str>, rules: &[&str]) -> Result<Project> {
    let root = Project::library("api-policy-fixture", source)?;
    configure(&root, profile, rules, "error", "")?;
    project::cargo_fmt(root.path())?;
    Ok(root)
}
fn configure(
    root: &Project,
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
    root.write(
        "rqlens.toml",
        &format!(
            "source_roots=['src']\noutput_dir='analysis'\n[rust]\nidentity_resolution='disabled'\n[verification]\ntimeout_seconds=30\n{profile}{rules}{extra}"
        ),
    )?;
    Ok(())
}
/// Rewrites `src/lib.rs` as `source`, formatted.
fn rewrite(root: &Project, source: &str) -> Result<()> {
    root.write("src/lib.rs", source)?;
    project::cargo_fmt(root.path())
}
fn invoke(root: &Project, args: &[&str], success: bool) -> Result<std::process::Output> {
    invoke_environment(root, args, success, &[])
}
fn invoke_environment(
    root: &Project,
    args: &[&str],
    success: bool,
    environment: &[(&str, &std::ffi::OsStr)],
) -> Result<std::process::Output> {
    let mut command = root.command(args);
    command
        .envs(environment.iter().copied())
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"));
    project::expect(&mut command, success)
}
/// `check`, which must pass or fail as `passes` says; its policy report.
fn check(root: &Project, passes: bool) -> Result<Value> {
    report::policy(&invoke(root, &["check"], passes)?)
}
/// Runs `measure` (which must succeed), then [`check`].
fn measure_and_check(root: &Project, measure: &[&str], passes: bool) -> Result<Value> {
    invoke(root, measure, true)?;
    check(root, passes)
}
fn api_health(root: &Project) -> Result<Value> {
    evidence::api_health(&root.config_path())
}
fn finding_count(policy: &Value, rule: &str) -> usize {
    policy["api_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["rule_id"] == rule)
        .count()
}
/// `sarif` exports exactly the report's API findings for `rule`.
fn assert_projection(root: &Project, policy: &Value, rule: &str) -> Result<()> {
    invoke(root, &["sarif"], true)?;
    report::assert_sarif_carries(&root.join("analysis"), policy, "api_findings", rule)
}

#[test]
fn native_documentation_counts_files_not_missing_items_and_projects_identically() -> Result<()> {
    let root = fixture(
        "#![recursion_limit=\"256\"]\npub struct S { pub field: u8 } impl S { pub fn answer(&self) -> u8 { self.field } }",
        None,
        &[DOCS],
    )?;
    invoke(&root, &["measure", "api-health"], true)?;
    let api = api_health(&root)?;
    let finding = &api["records"][0]["findings"][0];
    assert_eq!(finding["missing_public_item_count"], 3);
    assert_eq!(finding["missing_crate_documentation"], true);
    assert!(finding.get("line").is_none());
    let policy = check(&root, false)?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 1);
    assert_eq!(evaluation(&policy, DOCS)?["status"], "exceeded");
    assert_eq!(finding_count(&policy, DOCS), 1);
    assert_projection(&root, &policy, DOCS)?;
    let sarif = report::sarif(&root.join("analysis"), DOCS)?;
    assert!(
        sarif[0]["locations"][0]["physicalLocation"]
            .get("region")
            .is_none()
    );
    Ok(())
}

fn custom_root_fixture() -> Result<Project> {
    let root = fixture("", None, &[DOCS])?;
    std::fs::remove_file(root.join("src/lib.rs"))?;
    root.append("Cargo.toml", "[lib]\npath='src/entry.rs'\n")?
        .write(
            "src/entry.rs",
            "#![recursion_limit=\"128\"]\n/// Namespace.\npub mod visible; #[doc(hidden)] pub mod hidden; #[cfg(test)] mod support;",
        )?
        .write(
            "src/visible.rs",
            "/// A record.\npub struct Visible { /// A field.\npub field: u8 }",
        )?
        .write("src/hidden.rs", "pub struct Hidden; pub mod child;")?
        .write("src/hidden/child.rs", "generated_hidden!(); pub fn hidden() {}")?
        .write("src/support.rs", "generated_test_api!(); pub struct Missing;")?;
    Ok(root)
}

#[test]
fn native_documentation_repairs_hidden_test_and_custom_roots() -> Result<()> {
    let root = custom_root_fixture()?;
    let before = measure_and_check(&root, &["measure", "api-health"], false)?;
    assert_eq!(evaluation(&before, DOCS)?["observed"], 1);
    let entry = root.read("src/entry.rs")?;
    root.write(
        "src/entry.rs",
        &format!("#![doc = \"Crate contract.\"]\n{entry}"),
    )?;
    let policy = measure_and_check(&root, &["measure", "api-health"], true)?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 0);
    assert_eq!(evaluation(&policy, DOCS)?["evaluation_complete"], true);
    let api = api_health(&root)?;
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
    assert_projection(&root, &policy, DOCS)?;
    Ok(())
}

#[test]
fn a_shared_library_example_root_keeps_its_production_documentation_obligation() -> Result<()> {
    let root = fixture(
        "//! Shared crate.\npub struct Missing; pub fn main() {}",
        None,
        &[DOCS],
    )?;
    root.append(
        "Cargo.toml",
        "[lib]\nname='zzz_library'\npath='src/lib.rs'\n[[example]]\nname='aaa_example'\npath='src/lib.rs'\n",
    )?;
    let policy = measure_and_check(&root, &["measure", "api-health"], false)?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 1);
    let coverage = &api_health(&root)?["api_policy_coverage"]["files"][0];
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
    check(&root, false)?;
    let unknown = measure_and_check(&root, &["measure", "api-health"], false)?;
    assert!(evaluation(&unknown, DOCS)?["observed"].is_null());
    root.write("src/lib.rs", "//! Crate.\n/// A record.\npub struct Known;")?;
    check(&root, false)?;
    measure_and_check(&root, &["measure", "api-health"], true)?;
    // Evidence measured from other inputs never counts as a zero.
    root.append("src/lib.rs", "\n/// Another.\npub struct Added;")?;
    assert!(evaluation(&check(&root, false)?, DOCS)?["observed"].is_null());
    configure(&root, None, &[DOCS], "off", "")?;
    assert_eq!(
        evaluation(&check(&root, true)?, DOCS)?["status"],
        "disabled"
    );
    Ok(())
}

#[test]
fn native_waivers_and_path_exclusions_are_preserved_in_sarif_and_policy() -> Result<()> {
    let root = fixture("pub struct Missing;", None, &[DOCS])?;
    configure(
        &root,
        None,
        &[DOCS],
        "error",
        "[[policy.waivers]]\nrule_id='rust.api.public-docs'\npath='src/lib.rs'\nowner='api-team'\nreason='tracked documentation decision'\nexpires='2099-01-01'\n",
    )?;
    let policy = measure_and_check(&root, &["measure", "api-health"], true)?;
    assert_eq!(evaluation(&policy, DOCS)?["observed"], 0);
    assert_eq!(policy["waived_findings"].as_array().map(Vec::len), Some(1));
    invoke(&root, &["sarif"], true)?;
    let sarif = report::sarif(&root.join("analysis"), DOCS)?;
    assert_eq!(sarif[0]["suppressions"][0]["status"], "accepted");
    configure(
        &root,
        None,
        &[DOCS],
        "error",
        "exclude_paths=['src/lib.rs']\n",
    )?;
    let policy = measure_and_check(&root, &["measure", "api-health"], true)?;
    assert_eq!(evaluation(&policy, DOCS)?["excluded"], 1);
    assert_projection(&root, &policy, DOCS)?;
    Ok(())
}

#[test]
fn profile_positives_retain_original_identity_and_failed_execution_abstains() -> Result<()> {
    let root = fixture(
        "//! Crate.\n/// A token.\npub struct Token; impl Token { /// Return the unchanged token.\npub fn unchanged(self) -> Self { self } }",
        Some("library-v1"),
        &[DEBUG, SELF_USE],
    )?;
    let policy = measure_and_check(&root, &["verify"], false)?;
    for rule in [DEBUG, SELF_USE] {
        assert!(finding_count(&policy, rule) > 0, "{rule}: {policy}");
        let evaluation = evaluation(&policy, rule)?;
        assert_eq!(evaluation["status"], "incomplete");
        assert!(evaluation["observed"].is_null());
        assert!(evaluation["observed_findings"].as_u64().unwrap_or(0) > 0);
        assert_projection(&root, &policy, rule)?;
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
    let rules = [DEBUG, SELF_USE, "rust.api.must-use-candidate"];
    let root = fixture(MANUAL_DEBUG, Some("library-v1"), &rules)?;
    let policy = report::policy(&invoke(&root, &["enforce", "--practices-only"], true)?)?;
    for rule in rules {
        assert_eq!(evaluation(&policy, rule)?["observed"], 0);
    }
    configure(&root, Some("google-v1"), &[GLOB], "error", "")?;
    rewrite(
        &root,
        "pub mod values { pub const VALUE: u8 = 1; } use values::*; #[must_use] pub fn value() -> u8 { VALUE }",
    )?;
    assert!(finding_count(&measure_and_check(&root, &["verify"], false)?, GLOB) > 0);
    rewrite(&root, GLOB_EXCEPTIONS)?;
    let policy = report::policy(&invoke(&root, &["enforce", "--practices-only"], true)?)?;
    assert_eq!(evaluation(&policy, GLOB)?["observed"], 0);
    assert_projection(&root, &policy, GLOB)?;
    Ok(())
}

#[test]
fn profile_missing_disabled_and_failed_compile_cannot_establish_absence() -> Result<()> {
    let root = fixture(REPAIRED, None, &[DEBUG])?;
    check(&root, false)?;
    measure_and_check(&root, &["verify"], false)?;
    configure(&root, Some("application-v1"), &[DEBUG], "error", "")?;
    let disabled = measure_and_check(&root, &["verify"], false)?;
    assert!(
        evaluation(&disabled, DEBUG)?["reason"]
            .as_str()
            .context("reason")?
            .contains("not enabled")
    );
    configure(&root, Some("library-v1"), &[DEBUG], "error", "")?;
    rewrite(
        &root,
        &format!("{REPAIRED}\nfn broken() {{ let _value: u8 = \"wrong\"; }}"),
    )?;
    assert_no_debug_zero(&measure_and_check(&root, &["verify"], false)?)
}

/// The Debug rule could not be evaluated and counted no findings.
fn assert_no_debug_zero(policy: &Value) -> Result<()> {
    assert_eq!(evaluation(policy, DEBUG)?["status"], "incomplete");
    assert!(evaluation(policy, DEBUG)?["observed"].is_null());
    assert_eq!(finding_count(policy, DEBUG), 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn unavailable_profile_backend_never_establishes_a_stable_api_zero() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture(REPAIRED, Some("library-v1"), &[DEBUG])?;
    let bin = root.join("tools");
    root.write("tools/clippy-driver", "#!/bin/sh\nexit 127\n")?;
    std::fs::set_permissions(
        bin.join("clippy-driver"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").context("PATH")?,
    )))?;
    let environment = [("PATH", path.as_os_str())];
    invoke_environment(&root, &["verify"], true, &environment)?;
    let policy = report::policy(&invoke_environment(&root, &["check"], false, &environment)?)?;
    assert_no_debug_zero(&policy)
}

#[test]
fn missing_capability_and_arbitrary_compiler_ids_do_not_gain_negative_coverage() -> Result<()> {
    let compiler = "rust.compiler.missing-debug-implementations";
    let root = fixture(REPAIRED, Some("library-v1"), &[DEBUG, compiler])?;
    let policy = measure_and_check(&root, &["verify"], false)?;
    assert_eq!(evaluation(&policy, DEBUG)?["status"], "passed");
    assert_eq!(evaluation(&policy, compiler)?["status"], "incomplete");
    Ok(())
}

fn custom_api_fixture(source: &str) -> Result<Project> {
    let root = Project::empty()?;
    root.write("api/entry.rs", source)?.write(
        "Cargo.toml",
        "[package]\nname='api-policy-contract'\nversion='0.0.0'\nedition='2024'\n[lib]\npath='api/entry.rs'\n[workspace]\n",
    )?;
    root.write(
        "rqlens.toml",
        &format!(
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
        root.write("api/shared.rs", "pub fn undocumented() {}\n")?;
        let report = measure_and_check(&root, &["measure", "api-health"], false)?;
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
    root.write("src/main.rs", "fn main() {}\n")?.append(
        "Cargo.toml",
        "\n[dependencies]\nunavailable={path='absent-dependency'}\n",
    )?;
    let report = measure_and_check(&root, &["measure", "api-health"], false)?;
    let evaluated = evaluation(&report, DOCS)?;
    assert_eq!(
        evaluated["status"], "incomplete",
        "partial manifest target discovery must not misclassify the custom root as an ordinary documented module"
    );
    assert_eq!(evaluated["observed"], Value::Null);
    Ok(())
}
