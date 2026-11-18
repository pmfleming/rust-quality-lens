#[path = "support/evidence.rs"]
mod evidence;
#[path = "support/report.rs"]
mod report;
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

fn fixture(source: &str) -> Result<TempDir> {
    let root = tempfile::Builder::new()
        .prefix("rqlens-semantic-api-")
        .tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='semantic-fixture'\nversion='0.0.0'\nedition='2024'\n[workspace]\n[features]\nextra=[]\n",
    )?;
    fs::write(root.path().join("src/lib.rs"), source)?;
    configure(root.path(), "public_api_backend='rustdoc-json-v1'", "")?;
    Ok(root)
}
fn configure(root: &Path, verification: &str, policy: &str) -> Result<()> {
    fs::write(
        root.join("rqlens.toml"),
        format!(
            "project_root='.'\nsource_roots=['src']\noutput_dir='analysis'\n[verification]\n{verification}\n{policy}"
        ),
    )?;
    Ok(())
}
fn run(
    root: &Path,
    args: &[&str],
    bootstrap: bool,
    environment: &[(&str, &str)],
) -> Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command
        .current_dir(root)
        .args(args)
        .env_remove("RUSTC_BOOTSTRAP");
    if bootstrap {
        command.env("RUSTC_BOOTSTRAP", "1");
    }
    for (key, value) in environment {
        command.env(key, value);
    }
    let output = command.output()?;
    report::keep(&root.join("analysis"), args, &output.stdout);
    Ok(output)
}
fn measure(root: &Path, bootstrap: bool, environment: &[(&str, &str)]) -> Result<Value> {
    let output = run(root, &["measure", "semantic-api"], bootstrap, environment)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    read(root, "semantic_api.json").map(|value| value["data"].clone())
}
fn read(root: &Path, file: &str) -> Result<Value> {
    if file == "rust_practices.json" {
        return evidence::practices(&root.join("rqlens.toml"));
    }
    Ok(serde_json::from_slice(&fs::read(
        root.join("analysis").join(file),
    )?)?)
}
fn item<'a>(report: &'a Value, name: &str) -> Result<&'a Value> {
    report["items"]
        .as_array()
        .context("items")?
        .iter()
        .find(|item| item["name"] == name)
        .context("named definition")
}
const API: &str = "//! Crate documentation.\nmod private {\n /// Definition docs.\n #[derive(std::fmt::Debug)]\n pub struct Record { /// Field docs.\n pub field:u8, private:u8 }\n impl Record { /// Public method.\n pub fn method(&self) -> u8 { self.field + self.private } fn private_method(&self) {} }\n}\n/// Reexport docs.\npub use private::Record as Named;\n#[doc(hidden)] pub struct Hidden;\nstruct Private;\npub trait Debug {}\npub struct Collision; impl Debug for Collision {}\n/// Choice docs.\npub enum Choice { /// Variant.\n A { /// Member.\n field:u8 }, B(u8) }\npub trait Contract { /// Trait member.\n fn required(&self); }\nmacro_rules! generated { () => { #[doc=include_str!(\"generated.md\")] pub struct Generated; } }\ngenerated!();\n#[cfg(doc)] pub struct DocOnly;\n#[cfg(not(doc))] pub struct RuntimeOnly;\n#[cfg(feature=\"extra\")] pub struct Extra;\n";
#[test]
fn generated_export_graph_joins_members_docs_and_actual_standard_debug() -> Result<()> {
    let root = fixture(API)?;
    fs::write(
        root.path().join("src/generated.md"),
        "Expanded generated documentation.",
    )?;
    let report = measure(root.path(), true, &[])?;
    assert_eq!(report["summary"]["status"], "completed");
    assert_eq!(
        item(&report, "Record")?["standard_debug"]["status"],
        "standard-debug-implementation-observed"
    );
    assert_eq!(
        item(&report, "Collision")?["standard_debug"]["status"],
        "no-direct-standard-debug-implementation-observed"
    );
    for name in [
        "Hidden",
        "Private",
        "private_method",
        "private",
        "RuntimeOnly",
        "Extra",
    ] {
        assert!(item(&report, name).is_err(), "{name}");
    }
    for name in ["DocOnly", "field", "A", "B", "required", "method"] {
        item(&report, name)?;
    }
    assert_eq!(
        item(&report, "Generated")?["definition_docs"]["text"],
        "Expanded generated documentation."
    );
    assert_eq!(
        item(&report, "Record")?["definition_docs"]["text"],
        "Definition docs."
    );
    let export = report["exports"]
        .as_array()
        .context("exports")?
        .iter()
        .find(|row| row["kind"] == "reexport")
        .context("reexport")?;
    assert_eq!(export["reexport_docs"], "Reexport docs.");
    assert!(export["inherited_docs"].is_null());
    assert_eq!(report["scope"]["cfg_doc"], true);
    assert_eq!(
        report["experimental_provenance"]["bootstrap_set_by_rqlens"],
        false
    );
    Ok(())
}
#[test]
fn features_and_profile_cfg_are_captured_from_actual_cargo_artifacts() -> Result<()> {
    let root = fixture(
        "//! Crate.\n#[cfg(feature=\"extra\")] pub struct Extra;\n#[cfg(debug_assertions)] pub struct DebugMode;\n#[cfg(semantic_mode)] pub struct CustomCfg;\n",
    )?;
    let base = measure(
        root.path(),
        true,
        &[
            ("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "false"),
            ("RUSTDOCFLAGS", ""),
        ],
    )?;
    assert!(item(&base, "Extra").is_err());
    item(&base, "DebugMode")?; // rustdoc's cfg is not inferred from Cargo runtime profile metadata.
    assert!(item(&base, "CustomCfg").is_err());
    configure(
        root.path(),
        "public_api_backend='rustdoc-json-v1'\nfeatures=['extra']",
        "",
    )?;
    let extra = measure(
        root.path(),
        true,
        &[
            ("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "true"),
            ("RUSTDOCFLAGS", "--cfg semantic_mode"),
        ],
    )?;
    item(&extra, "Extra")?;
    item(&extra, "DebugMode")?;
    item(&extra, "CustomCfg")?;
    assert_eq!(
        extra["contexts"][0]["cargo_compilation_artifact"]["features"][0],
        "extra"
    );
    assert_eq!(
        extra["contexts"][0]["cargo_compilation_artifact"]["profile"]["debug_assertions"],
        true
    );
    assert_ne!(
        base["contexts"][0]["context_id"],
        extra["contexts"][0]["context_id"]
    );
    Ok(())
}
#[test]
fn disabled_and_stable_unsupported_captures_never_establish_zero_or_read_stale_json() -> Result<()>
{
    let root = fixture("//! Crate.\npub struct Present;\n")?;
    let supported = measure(root.path(), true, &[])?;
    item(&supported, "Present")?;
    let unavailable = measure(root.path(), false, &[])?;
    assert_eq!(unavailable["summary"]["status"], "unavailable");
    assert!(unavailable["summary"]["item_count"].is_null());
    assert_eq!(unavailable["items"].as_array().map(Vec::len), Some(0));
    assert_ne!(
        supported["contexts"][0]["capture"]["private_target_directory"],
        unavailable["contexts"][0]["capture"]["private_target_directory"]
    );
    configure(root.path(), "public_api=false", "")?;
    let disabled = measure(root.path(), false, &[])?;
    assert_eq!(disabled["summary"]["status"], "disabled");
    assert!(disabled["summary"]["item_count"].is_null());
    Ok(())
}
#[test]
fn failed_compilation_does_not_parse_prior_successful_output() -> Result<()> {
    let root = fixture("//! Crate.\npub struct Previous;\n")?;
    item(&measure(root.path(), true, &[])?, "Previous")?;
    fs::write(
        root.path().join("src/lib.rs"),
        "compile_error!(\"deliberate failure\");",
    )?;
    let failed = measure(root.path(), true, &[])?;
    assert_eq!(failed["summary"]["status"], "unavailable");
    assert!(failed["summary"]["item_count"].is_null());
    assert!(item(&failed, "Previous").is_err());
    assert_eq!(
        failed["contexts"][0]["capture"]["output_reused_after_failure"],
        false
    );
    Ok(())
}
fn dependency(root: &Path, package: &str, library: &str, source: &str) -> Result<()> {
    let manifest = root.join("Cargo.toml");
    let text =
        fs::read_to_string(&manifest)?.replace("[workspace]", "[workspace]\nexclude=['dep']");
    fs::write(
        manifest,
        format!("{text}\n[dependencies]\n{library}={{package='{package}',path='dep'}}\n"),
    )?;
    fs::create_dir_all(root.join("dep/src"))?;
    fs::write(
        root.join("dep/Cargo.toml"),
        format!(
            "[package]\nname='{package}'\nversion='0.2.3'\nedition='2024'\n[lib]\nname='{library}'\n"
        ),
    )?;
    fs::write(root.join("dep/src/lib.rs"), source)?;
    Ok(())
}
#[test]
fn external_reexport_binds_exact_same_capture_artifact_not_a_name_guess() -> Result<()> {
    let root =
        fixture("//! Crate.\n#[doc(no_inline)] pub use api_dep::External as ExternalAlias;\n")?;
    dependency(
        root.path(),
        "actual-dependency",
        "api_dep",
        "//! Dependency.\npub struct External;\n",
    )?;
    let report = measure(root.path(), true, &[])?;
    assert_eq!(report["summary"]["status"], "partial");
    let dependencies = report["contexts"][0]["inventory"]["public_dependencies"]
        .as_array()
        .context("public dependencies")?;
    let joined = dependencies
        .iter()
        .find(|row| row["provenance"]["status"] == "cargo-artifact-path-match")
        .context("actual artifact join")?;
    assert_eq!(
        joined["provenance"]["binding"]["package"]["name"],
        "actual-dependency"
    );
    assert_eq!(
        joined["provenance"]["binding"]["package"]["version"],
        "0.2.3"
    );
    assert_eq!(
        report["contexts"][0]["inventory"]["components"]["dependency_package_joins"]["complete"],
        false
    );
    Ok(())
}
#[test]
fn attached_impl_traits_bounds_and_member_signatures_expose_dependency_relationships() -> Result<()>
{
    let root = fixture(
        "//! Crate.\n/// See [api_dep::DocOnly].\npub struct Public<T>(std::marker::PhantomData<T>);\nimpl<T: api_dep::Bound> api_dep::Operation for Public<T> { type Output = api_dep::Request; fn operate(&self, _: api_dep::Request) -> api_dep::Response { api_dep::Response } }\nimpl<T> Public<T> { fn private_signature(&self, _: api_dep::PrivateOnly) {} }\n",
    )?;
    dependency(
        root.path(),
        "impl-dependency",
        "api_dep",
        "//! Dependency.\npub trait Bound {}\npub struct Request; pub struct Response; pub struct PrivateOnly; pub struct DocOnly;\npub trait Operation { type Output; fn operate(&self, input: Request) -> Response; }\n",
    )?;
    let report = measure(root.path(), true, &[])?;
    let rows = report["contexts"][0]["inventory"]["public_dependencies"]
        .as_array()
        .context("dependencies")?;
    let joined = rows
        .iter()
        .find(|row| row["provenance"]["binding"]["package"]["name"] == "impl-dependency")
        .context("attached dependency")?;
    assert_eq!(joined["provenance"]["status"], "cargo-artifact-path-match");
    let relationships = joined["relationships"]
        .as_array()
        .context("relationships")?;
    for component in ["trait", "generics"] {
        assert!(
            relationships
                .iter()
                .any(|row| row["kind"] == "attached-implementation-header"
                    && row["component"] == component)
        );
    }
    assert!(
        relationships
            .iter()
            .any(|row| row["kind"] == "attached-implementation-member-signature")
    );
    let paths = joined["referenced_paths"].to_string();
    for name in ["Operation", "Bound", "Request", "Response"] {
        assert!(paths.contains(name), "{name}: {paths}");
    }
    for name in ["PrivateOnly", "DocOnly"] {
        assert!(!paths.contains(name), "{name}: {paths}");
    }
    Ok(())
}

#[test]
fn an_external_core_name_collision_cannot_be_certified_as_standard_debug() -> Result<()> {
    let root = fixture(
        "//! Crate.\npub struct Pretender; impl core::fmt::Debug for Pretender {}\n#[derive(std::fmt::Debug)] pub struct Real;\n",
    )?;
    dependency(
        root.path(),
        "pretend-core",
        "core",
        "//! Not standard core.\npub mod fmt { pub trait Debug {} }\n",
    )?;
    let report = measure(root.path(), true, &[])?;
    assert_ne!(
        item(&report, "Pretender")?["standard_debug"]["status"],
        "standard-debug-implementation-observed"
    );
    assert_eq!(report["summary"]["status"], "partial");
    Ok(())
}

#[test]
fn shared_source_library_contexts_are_not_merged() -> Result<()> {
    let root = fixture("//! Crate.\n")?;
    fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers=['a','b']\nresolver='3'\n",
    )?;
    fs::write(
        root.path().join("shared.rs"),
        "//! Shared source.\npub struct Shared;\n",
    )?;
    for name in ["a", "b"] {
        fs::create_dir(root.path().join(name))?;
        fs::write(
            root.path().join(name).join("Cargo.toml"),
            format!(
                "[package]\nname='{name}'\nversion='0.0.0'\nedition='2024'\n[lib]\npath='../shared.rs'\n"
            ),
        )?;
    }
    let report = measure(root.path(), true, &[])?;
    let contexts = report["contexts"].as_array().context("contexts")?;
    assert_eq!(contexts.len(), 2);
    assert_ne!(contexts[0]["context_id"], contexts[1]["context_id"]);
    assert_eq!(
        report["items"]
            .as_array()
            .context("items")?
            .iter()
            .filter(|item| item["name"] == "Shared")
            .count(),
        2
    );
    Ok(())
}
#[test]
fn standard_profile_environment_change_rejects_reuse_of_executed_lint_evidence() -> Result<()> {
    let root = fixture(
        "//! Crate.\n/// Configured-only API.\n#[cfg(debug_assertions)]\npub struct Configured;\n",
    )?;
    configure(
        root.path(),
        "lint_profile='library-v1'",
        "[policy.rules.\"rust.api.public-debug\"]\nlevel='error'\nmax=0\n",
    )?;
    let format = Command::new("cargo")
        .current_dir(root.path())
        .args(["fmt", "--all"])
        .output()?;
    assert!(format.status.success());
    let inactive = &[("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "false")];
    let active = &[("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "true")];
    assert!(
        run(root.path(), &["verify"], false, inactive)?
            .status
            .success()
    );
    let original = read(root.path(), "rust_practices.json")?;
    assert!(
        run(root.path(), &["check"], false, inactive)?
            .status
            .success()
    );
    let changed = run(root.path(), &["check"], false, active)?;
    assert!(!changed.status.success());
    let policy = read(root.path(), "policy_report.json")?;
    assert!(
        policy["artifact_status"].to_string().contains("stale"),
        "{policy}"
    );
    let evaluation = policy["policy_rule_evaluations"]
        .as_array()
        .context("evaluations")?
        .iter()
        .find(|row| row["rule_id"] == "rust.api.public-debug")
        .context("Debug rule")?;
    assert_eq!(evaluation["status"], "incomplete");
    assert!(evaluation["observed"].is_null());
    assert_eq!(
        read(root.path(), "rust_practices.json")?["input_fingerprint"],
        original["input_fingerprint"]
    );
    assert!(
        run(root.path(), &["verify"], false, active)?
            .status
            .success()
    );
    assert!(
        !run(root.path(), &["check"], false, active)?
            .status
            .success()
    );
    let repaired = read(root.path(), "policy_report.json")?;
    let evaluation = repaired["policy_rule_evaluations"]
        .as_array()
        .context("rule evaluations after verification")?
        .iter()
        .find(|row| row["rule_id"] == "rust.api.public-debug")
        .context("Debug rule after verification")?;
    assert_eq!(evaluation["observed_findings"], 1);
    Ok(())
}
