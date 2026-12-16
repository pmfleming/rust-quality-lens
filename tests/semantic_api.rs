#[path = "support/evidence.rs"]
pub mod evidence;
#[cfg(unix)]
#[path = "support/fake.rs"]
pub mod fake;
#[path = "support/project.rs"]
pub mod project;
#[path = "support/report.rs"]
pub mod report;
use anyhow::{Context, Result};
use project::Project;
use serde_json::Value;
use std::process::Output;

fn fixture(source: &str) -> Result<Project> {
    let root = Project::library("semantic-fixture", source)?;
    root.append("Cargo.toml", "[features]\nextra=[]\n")?;
    configure(&root, "public_api_backend='rustdoc-json-v1'", "")?;
    Ok(root)
}
fn configure<'a>(root: &'a Project, verification: &str, policy: &str) -> Result<&'a Project> {
    let config = format!(
        "project_root='.'\nsource_roots=['src']\noutput_dir='analysis'\n[verification]\n{verification}\n{policy}"
    );
    root.write("rqlens.toml", &config)
}
/// `rqlens <args>` with nightly rustdoc features allowed when `bootstrap`
/// says, which must succeed exactly when `success` says.
fn run(
    root: &Project,
    args: &[&str],
    bootstrap: bool,
    environment: &[(&str, &str)],
    success: bool,
) -> Result<Output> {
    let mut command = root.command(args);
    command.env_remove("RUSTC_BOOTSTRAP");
    if bootstrap {
        command.env("RUSTC_BOOTSTRAP", "1");
    }
    project::expect(command.envs(environment.iter().copied()), success)
}
fn measure(root: &Project, bootstrap: bool, environment: &[(&str, &str)]) -> Result<Value> {
    run(
        root,
        &["measure", "semantic-api"],
        bootstrap,
        environment,
        true,
    )?;
    let config = root.config_path();
    let select =
        |table: &str| evidence::tool_rows(&config, table, "semantic-api").map(Value::Array);
    Ok(serde_json::json!({
        "summary": select("api_inventory")?[0],
        "items": select("api_item")?,
        "exports": select("api_export")?,
        "contexts": select("api_context")?,
        "dependencies": select("api_dependency")?,
        "relationships": select("api_relationship")?,
    }))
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
    root.write("src/generated.md", "Expanded generated documentation.")?;
    let report = measure(&root, true, &[])?;
    assert_eq!(report["summary"]["status"], "completed");
    assert_eq!(
        item(&report, "Record")?["standard_debug"],
        "standard-debug-implementation-observed"
    );
    assert_eq!(
        item(&report, "Collision")?["standard_debug"],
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
        item(&report, "Generated")?["docs"],
        "Expanded generated documentation."
    );
    assert_eq!(item(&report, "Record")?["docs"], "Definition docs.");
    let export = report["exports"]
        .as_array()
        .context("exports")?
        .iter()
        .find(|row| row["kind"] == "reexport")
        .context("reexport")?;
    assert_eq!(export["reexport_docs"], "Reexport docs.");
    assert_eq!(report["summary"]["bootstrap_inherited"], "1");
    Ok(())
}
#[test]
fn features_and_profile_cfg_are_captured_from_actual_cargo_artifacts() -> Result<()> {
    let root = fixture(
        "//! Crate.\n#[cfg(feature=\"extra\")] pub struct Extra;\n#[cfg(debug_assertions)] pub struct DebugMode;\n#[cfg(semantic_mode)] pub struct CustomCfg;\n",
    )?;
    let debug_assertions = "CARGO_PROFILE_DEV_DEBUG_ASSERTIONS";
    let base = measure(
        &root,
        true,
        &[(debug_assertions, "false"), ("RUSTDOCFLAGS", "")],
    )?;
    assert!(item(&base, "Extra").is_err());
    item(&base, "DebugMode")?; // rustdoc's cfg is not inferred from Cargo runtime profile metadata.
    assert!(item(&base, "CustomCfg").is_err());
    configure(
        &root,
        "public_api_backend='rustdoc-json-v1'\nfeatures=['extra']",
        "",
    )?;
    let flags = ("RUSTDOCFLAGS", "--cfg semantic_mode");
    let extra = measure(&root, true, &[(debug_assertions, "true"), flags])?;
    for name in ["Extra", "DebugMode", "CustomCfg"] {
        item(&extra, name)?;
    }
    assert_eq!(extra["contexts"][0]["features"], "extra");
    assert_eq!(extra["contexts"][0]["debug_assertions"], 1);
    assert_ne!(
        base["contexts"][0]["context_id"],
        extra["contexts"][0]["context_id"]
    );
    Ok(())
}
/// The summary said the API could not be captured and counted nothing.
fn assert_uncounted(report: &Value, status: &str) {
    assert_eq!(report["summary"]["status"], status);
    assert!(report["summary"]["item_count"].is_null());
}
#[test]
fn disabled_and_stable_unsupported_captures_never_establish_zero_or_read_stale_json() -> Result<()>
{
    let root = fixture("//! Crate.\npub struct Present;\n")?;
    let supported = measure(&root, true, &[])?;
    item(&supported, "Present")?;
    let unavailable = measure(&root, false, &[])?;
    assert_uncounted(&unavailable, "unavailable");
    assert_eq!(unavailable["items"].as_array().map(Vec::len), Some(0));
    assert_ne!(
        supported["contexts"][0]["private_target_directory"],
        unavailable["contexts"][0]["private_target_directory"]
    );
    configure(&root, "public_api=false", "")?;
    assert_uncounted(&measure(&root, false, &[])?, "disabled");
    Ok(())
}
#[test]
fn failed_compilation_does_not_parse_prior_successful_output() -> Result<()> {
    let root = fixture("//! Crate.\npub struct Previous;\n")?;
    item(&measure(&root, true, &[])?, "Previous")?;
    root.write("src/lib.rs", "compile_error!(\"deliberate failure\");")?;
    let failed = measure(&root, true, &[])?;
    assert_uncounted(&failed, "unavailable");
    assert!(item(&failed, "Previous").is_err());
    assert_eq!(failed["contexts"][0]["output_reused_after_failure"], 0);
    Ok(())
}
/// A path dependency `library` from package `package` with `source`.
fn dependency(root: &Project, package: &str, library: &str, source: &str) -> Result<()> {
    root.replace("Cargo.toml", "[workspace]", "[workspace]\nexclude=['dep']")?
        .append(
            "Cargo.toml",
            &format!("\n[dependencies]\n{library}={{package='{package}',path='dep'}}\n"),
        )?
        .write(
            "dep/Cargo.toml",
            &format!(
                "[package]\nname='{package}'\nversion='0.2.3'\nedition='2024'\n[lib]\nname='{library}'\n"
            ),
        )?
        .write("dep/src/lib.rs", source)?;
    Ok(())
}
#[test]
fn external_reexport_binds_exact_same_capture_artifact_not_a_name_guess() -> Result<()> {
    let root =
        fixture("//! Crate.\n#[doc(no_inline)] pub use api_dep::External as ExternalAlias;\n")?;
    dependency(
        &root,
        "actual-dependency",
        "api_dep",
        "//! Dependency.\npub struct External;\n",
    )?;
    let report = measure(&root, true, &[])?;
    assert_eq!(report["summary"]["status"], "partial");
    let joined = report["dependencies"]
        .as_array()
        .context("public dependencies")?
        .iter()
        .find(|row| row["provenance"] == "cargo-artifact-path-match")
        .context("actual artifact join")?;
    assert_eq!(joined["package_name"], "actual-dependency");
    assert_eq!(joined["package_version"], "0.2.3");
    assert_eq!(report["contexts"][0]["dependency_joins_complete"], 0);
    Ok(())
}
#[test]
fn attached_impl_traits_bounds_and_member_signatures_expose_dependency_relationships() -> Result<()>
{
    let root = fixture(
        "//! Crate.\n/// See [api_dep::DocOnly].\npub struct Public<T>(std::marker::PhantomData<T>);\nimpl<T: api_dep::Bound> api_dep::Operation for Public<T> { type Output = api_dep::Request; fn operate(&self, _: api_dep::Request) -> api_dep::Response { api_dep::Response } }\nimpl<T> Public<T> { fn private_signature(&self, _: api_dep::PrivateOnly) {} }\n",
    )?;
    dependency(
        &root,
        "impl-dependency",
        "api_dep",
        "//! Dependency.\npub trait Bound {}\npub struct Request; pub struct Response; pub struct PrivateOnly; pub struct DocOnly;\npub trait Operation { type Output; fn operate(&self, input: Request) -> Response; }\n",
    )?;
    let report = measure(&root, true, &[])?;
    let rows = report["dependencies"].as_array().context("dependencies")?;
    let joined = rows
        .iter()
        .find(|row| row["package_name"] == "impl-dependency")
        .context("attached dependency")?;
    assert_eq!(joined["provenance"], "cargo-artifact-path-match");
    let relationships = report["relationships"]
        .as_array()
        .context("relationships")?
        .iter()
        .filter(|row| row["crate_id"] == joined["crate_id"])
        .collect::<Vec<_>>();
    let related = |kind: &str, component: Option<&str>| {
        relationships.iter().any(|row| {
            row["kind"] == kind && component.is_none_or(|component| row["component"] == component)
        })
    };
    assert!(related("attached-implementation-header", Some("trait")));
    assert!(related("attached-implementation-header", Some("generics")));
    assert!(related("attached-implementation-member-signature", None));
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
        &root,
        "pretend-core",
        "core",
        "//! Not standard core.\npub mod fmt { pub trait Debug {} }\n",
    )?;
    let report = measure(&root, true, &[])?;
    assert_ne!(
        item(&report, "Pretender")?["standard_debug"],
        "standard-debug-implementation-observed"
    );
    assert_eq!(report["summary"]["status"], "partial");
    Ok(())
}

#[test]
fn shared_source_library_contexts_are_not_merged() -> Result<()> {
    let root = fixture("//! Crate.\n")?;
    root.write(
        "Cargo.toml",
        "[workspace]\nmembers=['a','b']\nresolver='3'\n",
    )?
    .write("shared.rs", "//! Shared source.\npub struct Shared;\n")?;
    for name in ["a", "b"] {
        root.write(
            &format!("{name}/Cargo.toml"),
            &format!(
                "[package]\nname='{name}'\nversion='0.0.0'\nedition='2024'\n[lib]\npath='../shared.rs'\n"
            ),
        )?;
    }
    let report = measure(&root, true, &[])?;
    let contexts = report["contexts"].as_array().context("contexts")?;
    assert_eq!(contexts.len(), 2);
    assert_ne!(contexts[0]["context_id"], contexts[1]["context_id"]);
    let items = report["items"].as_array().context("items")?;
    let shared = items.iter().filter(|item| item["name"] == "Shared");
    assert_eq!(shared.count(), 2);
    Ok(())
}
#[test]
fn standard_profile_environment_change_rejects_reuse_of_executed_lint_evidence() -> Result<()> {
    let root = fixture(
        "//! Crate.\n/// Configured-only API.\n#[cfg(debug_assertions)]\npub struct Configured;\n",
    )?;
    let rule = "rust.api.public-debug";
    configure(
        &root,
        "lint_profile='library-v1'",
        &format!("[policy.rules.{rule:?}]\nlevel='error'\nmax=0\n"),
    )?;
    project::cargo_fmt(root.path())?;
    let inactive = &[("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "false")];
    let active = &[("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "true")];
    let check = |environment, success| -> Result<Value> {
        report::policy(&run(&root, &["check"], false, environment, success)?)
    };
    run(&root, &["verify"], false, inactive, true)?;
    let fingerprint = || -> Result<Value> {
        Ok(evidence::practices(&root.config_path())?["input_fingerprint"].clone())
    };
    let original = fingerprint()?;
    check(inactive, true)?;
    let policy = check(active, false)?;
    assert!(
        policy["artifact_status"].to_string().contains("stale"),
        "{policy}"
    );
    let evaluation = report::evaluation(&policy, rule)?;
    assert_eq!(evaluation["status"], "incomplete");
    assert!(evaluation["observed"].is_null());
    assert_eq!(fingerprint()?, original);
    run(&root, &["verify"], false, active, true)?;
    let repaired = check(active, false)?;
    assert_eq!(report::evaluation(&repaired, rule)?["observed_findings"], 1);
    Ok(())
}

/// Without the rustdoc backend, cargo-public-api's signature lines are the
/// items; its headings and blank lines are not, and a missing tool counts
/// nothing.
#[cfg(unix)]
#[test]
fn cargo_public_api_signatures_are_the_items_and_a_missing_tool_counts_none() -> Result<()> {
    let root = fixture("//! Crate.\npub fn answer() -> u8 { 42 }\n")?;
    configure(&root, "public_api=true", "")?;
    let scratch = tempfile::tempdir()?;
    let listing = scratch.path().join("public-api.txt");
    std::fs::write(
        &listing,
        "Public API of semantic-fixture\n\npub fn semantic_fixture::answer() -> u8\npub mod semantic_fixture\n",
    )?;
    let history = scratch.path().join("runs.db");
    let measure = |environment: &[(&str, &str)]| -> Result<Value> {
        let args = ["measure", "semantic-api"];
        fake::faked(&root, &history, &args, fake::NO_TRIGGER, environment)?.succeeded()?;
        root.row("SELECT status, item_count FROM api_inventory")
    };
    let listed = measure(&[("FAKE_PUBLIC_API", &listing.to_string_lossy())])?;
    assert_eq!(
        listed,
        serde_json::json!({"status": "completed", "item_count": 2})
    );
    let items = root.query("SELECT signature, backend FROM api_item ORDER BY signature")?;
    assert_eq!(
        items,
        [
            serde_json::json!({"signature": "pub fn semantic_fixture::answer() -> u8", "backend": "cargo-public-api"}),
            serde_json::json!({"signature": "pub mod semantic_fixture", "backend": "cargo-public-api"}),
        ]
    );
    let missing = measure(&[])?;
    assert_eq!(
        missing,
        serde_json::json!({"status": "unavailable", "item_count": null})
    );
    Ok(())
}
