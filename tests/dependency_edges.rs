//! Which dependency edges the map sees: paths read through the names a file
//! imports, references to a module, paths in macro arguments, and method
//! calls and field accesses.
#[path = "support/project.rs"]
pub mod project;
use project::Project;
use serde_json::{Value, json};
use std::process::Command;

/// A library whose dependencies are each written in a way the lens once
/// missed: `flow::analyze` through `use super::flow`, a module whose file
/// starts with `use`, `slow::check` inside `vec![…]`, and `Widget::make`
/// through `use crate::types::Widget` where `make` is defined in an impl
/// block of a child module of `types`; and `audit`, which reaches `settings`
/// only through a method call and a field access on a value `report` gives
/// it. `flow::analyze` and `audit`'s members follow crabs on their line,
/// characters outside the Basic Multilingual Plane, which are one character
/// but two UTF-16 units each.
fn fixture(resolution: &str) -> anyhow::Result<Project> {
    let lib = "pub mod audit;\npub mod balance;\npub mod checks;\npub mod report;\npub mod settings;\npub mod types;\n";
    let project = Project::library("edges", lib)?;
    project
        .write(
            "rqlens.toml",
            &format!(
                "source_roots = ['src']\n[rust]\nidentity_resolution = '{resolution}'\nidentity_timeout_seconds = 120\n"
            ),
        )?
        .write(
            "src/balance.rs",
            "mod flow;\nmod inventory;\n\npub struct Pair;\n\npub fn total() -> usize {\n    inventory::count(Pair)\n}\n",
        )?
        .write(
            "src/balance/flow.rs",
            "use super::Pair;\n\npub fn analyze(_pair: &Pair) -> usize {\n    1\n}\n",
        )?
        .write(
            "src/balance/inventory.rs",
            "use super::{Pair, flow};\n\npub fn count(pair: Pair) -> usize {\n    let _ = \"🦀\"; flow::analyze(&pair)\n}\n",
        )?
        .write(
            "src/checks/mod.rs",
            "mod slow;\n\npub fn all() -> Vec<usize> {\n    vec![slow::check(), 2]\n}\n",
        )?
        .write("src/checks/slow.rs", "pub fn check() -> usize {\n    1\n}\n")?
        .write(
            "src/types.rs",
            "mod widget_ops;\n\npub struct Widget {\n    pub size: usize,\n}\n",
        )?
        .write(
            "src/types/widget_ops.rs",
            "impl super::Widget {\n    pub fn make() -> Self {\n        Self { size: 1 }\n    }\n}\n",
        )?
        .write(
            "src/report.rs",
            "use crate::balance;\nuse crate::types::Widget;\n\npub fn render() -> usize {\n    balance::total() + Widget::make().size\n}\n\npub fn settings() -> crate::settings::Settings {\n    crate::settings::load()\n}\n",
        )?
        .write(
            "src/settings.rs",
            "pub struct Settings {\n    pub root: usize,\n}\n\nimpl Settings {\n    pub fn fingerprint(&self) -> usize {\n        self.root\n    }\n}\n\npub fn load() -> Settings {\n    Settings { root: 1 }\n}\n",
        )?
        .write(
            "src/audit.rs",
            "pub fn audit() -> usize {\n    let settings = crate::report::settings();\n    let _ = \"🦀🦀\"; settings.fingerprint() + settings.root\n}\n",
        )?;
    project.commit_all("initial")?;
    project.run(&["measure", "map"])?;
    Ok(project)
}

/// The dependency edges of `project`'s map, without the package and target
/// prefix, with their identity backends.
fn edges(project: &Project) -> anyhow::Result<Vec<Value>> {
    let rows = project.query(
        "SELECT source, target, identity_backends FROM map_edge WHERE kind = 'dependency' ORDER BY source, target",
    )?;
    let short = |value: &Value| {
        value
            .as_str()
            .unwrap_or_default()
            .replace("edges::edges::", "")
    };
    Ok(rows
        .iter()
        .map(|row| {
            json!([
                short(&row["source"]),
                short(&row["target"]),
                row["identity_backends"]
            ])
        })
        .collect())
}

#[test]
fn resolved_edges_include_imports_modules_macro_arguments_and_members() -> anyhow::Result<()> {
    let mut version = Command::new("rust-analyzer");
    if version.arg("--version").output().is_err() {
        return Ok(());
    }
    let project = fixture("required")?;
    let edges = edges(&project)?;
    for (source, target) in [
        ("balance::inventory", "balance::flow"),
        ("checks", "checks::slow"),
        ("report", "types::widget_ops"),
        ("report", "balance"),
        ("report", "types"),
        ("audit", "settings"),
    ] {
        assert!(
            edges.contains(&json!([source, target, "rust_analyzer"])),
            "{source} -> {target} in {edges:?}"
        );
    }
    let symbols = project.row(
        "SELECT symbol_identities FROM map_edge WHERE source = 'edges::edges::balance::inventory' AND target = 'edges::edges::balance::flow'",
    )?;
    assert_eq!(
        symbols["symbol_identities"],
        "edges::edges::balance::flow,edges::edges::balance::flow::analyze",
        "the module itself and the function, not the file's first word"
    );
    let audit = project.row(
        "SELECT symbol_identities FROM map_edge WHERE source = 'edges::edges::audit' AND target = 'edges::edges::settings'",
    )?;
    assert_eq!(
        audit["symbol_identities"],
        "edges::edges::settings::fingerprint,edges::edges::settings::root",
        "each reference is asked where it is, after the crabs"
    );
    Ok(())
}

/// Without resolution the same paths are read through the file's imports and
/// marked as syntax evidence; an impl block's module, and what a method call
/// or field access reaches, are not guessed.
#[test]
fn syntax_fallback_reads_imports_and_macro_arguments() -> anyhow::Result<()> {
    let project = fixture("disabled")?;
    let edges = edges(&project)?;
    for (source, target) in [
        ("balance::inventory", "balance::flow"),
        ("checks", "checks::slow"),
        ("report", "types"),
    ] {
        assert!(
            edges.contains(&json!([source, target, "syntax_fallback"])),
            "{source} -> {target} in {edges:?}"
        );
    }
    assert!(!edges.iter().any(|edge| edge[1] == "types::widget_ops"));
    assert!(!edges.contains(&json!(["audit", "settings", "syntax_fallback"])));
    Ok(())
}

/// A library whose `platform`, `gated` and `hidden` modules reach `settings`
/// only in code no target compiles under the analyzer's configuration
/// (every feature, `cfg(test)`): under `all(unix, windows)`, `not(test)`,
/// `cfg_attr(test, cfg(any()))` and, for the whole of `hidden`, a module
/// declaration under an absent feature. `probe` reaches it through both
/// branches of `if cfg!(…)`, which are compiled, and `custom` under a cfg
/// only a build script could set, which the lens cannot evaluate.
fn conditional_fixture(resolution: &str) -> anyhow::Result<Project> {
    let lib = "pub mod custom;\npub mod gated;\n#[cfg(feature = \"absent\")]\nmod hidden;\npub mod other;\npub mod platform;\npub mod probe;\npub mod settings;\n";
    let project = Project::library("conditional", lib)?;
    let settings = "pub struct Settings {\n    pub root: usize,\n}\n\nimpl Settings {\n    pub fn fingerprint(&self) -> usize {\n        self.root\n    }\n}\n\npub fn load() -> Settings {\n    Settings { root: 1 }\n}\n";
    project
        .write(
            "rqlens.toml",
            &format!(
                "source_roots = ['src']\n[rust]\nidentity_resolution = '{resolution}'\nidentity_timeout_seconds = 120\n"
            ),
        )?
        .write("src/settings.rs", settings)?
        .write("src/other.rs", "pub fn run() -> usize {\n    1\n}\n")?
        .write(
            "src/platform.rs",
            "#[cfg(all(unix, windows))]\npub fn native() -> usize {\n    crate::settings::load().fingerprint()\n}\n\n#[cfg(not(all(unix, windows)))]\npub fn native() -> usize {\n    #[cfg(not(test))]\n    {\n        crate::settings::load();\n    }\n    crate::other::run()\n}\n",
        )?
        .write(
            "src/gated.rs",
            "#[cfg_attr(test, cfg(any()))]\npub fn gated() -> usize {\n    crate::settings::load().root\n}\n",
        )?
        .write(
            "src/hidden.rs",
            "pub fn hidden() -> usize {\n    crate::settings::load().root\n}\n",
        )?
        .write(
            "src/probe.rs",
            "pub fn probe() -> usize {\n    if cfg!(windows) { crate::settings::load().root } else { 0 }\n}\n",
        )?
        .write(
            "src/custom.rs",
            "#[cfg(custom_flag)]\npub fn custom() -> usize {\n    crate::settings::load().fingerprint()\n}\n",
        )?;
    project.commit_all("initial")?;
    project.run(&["measure", "map"])?;
    Ok(project)
}

/// The `semantic_identity` inputs the map's evidence records, by name.
fn semantic_inputs(project: &Project) -> anyhow::Result<std::collections::BTreeMap<String, Value>> {
    let rows = project.query(
        "SELECT name, count, text FROM artifact_input WHERE tool = 'map' AND name LIKE 'semantic_identity.%'",
    )?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let name = row["name"].as_str().unwrap_or_default().to_string();
            let value = if row["count"].is_null() {
                row["text"].clone()
            } else {
                row["count"].clone()
            };
            (name.replace("semantic_identity.", ""), value)
        })
        .collect())
}

/// References in code the measured target does not compile are not asked
/// and are no gap, but the evidence says how many there were and under
/// which conditions. A condition the lens cannot evaluate is no reason to
/// skip a reference; `cfg!(…)` is an expression, not inactive code.
#[test]
fn references_in_inactive_code_are_outside_the_measurement() -> anyhow::Result<()> {
    let mut version = Command::new("rust-analyzer");
    if version.arg("--version").output().is_err() {
        return Ok(());
    }
    let project = conditional_fixture("auto")?;
    let edges = edges(&project)?;
    let short = |edge: &Value| edge.to_string().replace("conditional::conditional::", "");
    let edges = edges.iter().map(short).collect::<Vec<_>>();
    assert!(
        edges.contains(&json!(["platform", "other", "rust_analyzer"]).to_string()),
        "{edges:?}"
    );
    assert!(
        edges.contains(&json!(["probe", "settings", "rust_analyzer"]).to_string()),
        "{edges:?}"
    );
    for source in ["platform", "gated", "hidden"] {
        let reaches = json!([source, "settings", "rust_analyzer"]).to_string();
        assert!(!edges.contains(&reaches), "{source}: {edges:?}");
    }
    let inputs = semantic_inputs(&project)?;
    assert_eq!(inputs["inactive_reference_count"], 7, "{inputs:?}");
    let conditions = inputs["inactive_conditions"].as_str().unwrap_or_default();
    for condition in ["all(unix, windows)", "not(test)", "feature = \"absent\""] {
        assert!(
            conditions.contains(condition),
            "{condition} in {conditions}"
        );
    }
    // `custom_flag` is not known false: its references are asked. The
    // analyzer, for which that code is inactive too, resolves the path but
    // cannot type the method call.
    assert!(
        edges.contains(&json!(["custom", "settings", "rust_analyzer"]).to_string()),
        "{edges:?}"
    );
    assert_eq!(inputs["unresolved_count"], 1, "{inputs:?}");
    Ok(())
}

/// Without the analyzer, inactive code adds no syntax edge either, and its
/// references are not counted as unresolved.
#[test]
fn syntax_fallback_leaves_out_inactive_code() -> anyhow::Result<()> {
    let project = conditional_fixture("disabled")?;
    let edges = edges(&project)?;
    let short = |edge: &Value| edge.to_string().replace("conditional::conditional::", "");
    let edges = edges.iter().map(short).collect::<Vec<_>>();
    assert!(
        edges.contains(&json!(["probe", "settings", "syntax_fallback"]).to_string()),
        "{edges:?}"
    );
    for source in ["platform", "gated", "hidden"] {
        let reaches = json!([source, "settings", "syntax_fallback"]).to_string();
        assert!(!edges.contains(&reaches), "{source}: {edges:?}");
    }
    let inputs = semantic_inputs(&project)?;
    assert_eq!(inputs["inactive_reference_count"], 7, "{inputs:?}");
    Ok(())
}
