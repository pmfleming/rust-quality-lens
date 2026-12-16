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
