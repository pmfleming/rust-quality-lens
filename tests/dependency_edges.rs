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
/// but two UTF-16 units each. The modules of [`RELATIVE`] reach their
/// ancestors and the crate root through `super::`, `crate::` and `self::`.
fn fixture(resolution: &str) -> anyhow::Result<Project> {
    let lib = "pub mod audit;\npub mod balance;\npub mod checks;\npub mod nested;\npub mod report;\npub mod rooted;\npub mod settings;\npub mod types;\npub mod upward;\n\npub const LIMIT: usize = 3;\n\npub fn version() -> usize {\n    self::checks::all().len()\n}\n";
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
        )?
        .write("src/rooted.rs", "pub fn limit() -> usize {\n    crate::LIMIT\n}\n")?
        .write("src/upward.rs", "pub fn limit() -> usize {\n    super::LIMIT\n}\n")?
        .write(
            "src/nested.rs",
            "pub mod deep;\n#[path = \"nested_extra.rs\"]\npub mod extra;\n\npub struct Shared;\n\npub fn base() -> usize {\n    1\n}\n\npub fn helper() -> usize {\n    inner::twice()\n}\n\nmod inner {\n    use super::*;\n\n    pub fn twice() -> usize {\n        let _ = Shared;\n        super::base() * 2\n    }\n}\n",
        )?
        .write(
            "src/nested_extra.rs",
            "pub fn more() -> usize {\n    super::base() + self::less()\n}\n\nfn less() -> usize {\n    0\n}\n",
        )?
        .write(
            "src/nested/deep.rs",
            "pub mod leaf;\n\npub fn depth() -> usize {\n    inline::up()\n}\n\nmod inline {\n    pub fn up() -> usize {\n        super::super::base()\n    }\n}\n",
        )?
        .write(
            "src/nested/deep/leaf.rs",
            "use super::super::*;\nuse crate::*;\n\npub fn leaf() -> usize {\n    super::depth() + base() + LIMIT\n}\n",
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

/// Each module of the fixture that names its ancestors or the crate root
/// relatively, with every module it depends on in the resolved graph. A
/// child depends on its parent like on any other module (`use super::Pair`,
/// `impl super::Widget`, `super::super::base()`, a glob of `super::super`);
/// an item of the crate root is the root's (`crate::LIMIT`, `super::LIMIT`
/// from a top-level module), and `self::` in the root names its children.
/// `super::` in an inline module is relative to that module, so `nested`'s
/// own `mod inner` adds nothing. A glob of `super` or `crate` alone, and a
/// name it brings into scope (`base()`), are not resolved, so `leaf` does
/// not depend on the root. `nested_extra`, mounted with `#[path]` as
/// `nested::extra`, counts from where it is mounted.
const RELATIVE: [(&str, &[&str]); 10] = [
    ("balance::flow", &["balance"]),
    ("balance::inventory", &["balance", "balance::flow"]),
    ("lib", &["checks"]),
    ("nested", &[]),
    ("nested::deep", &["nested"]),
    ("nested::deep::leaf", &["nested", "nested::deep"]),
    ("nested_extra", &["nested"]),
    ("rooted", &["lib"]),
    ("types::widget_ops", &["types"]),
    ("upward", &["lib"]),
];

/// Asserts that the modules of [`RELATIVE`] have exactly its edges, each
/// from `backend`.
fn assert_relative_edges(edges: &[Value], backend: &str) {
    for (source, expected) in RELATIVE {
        let found = edges
            .iter()
            .filter(|edge| edge[0] == source)
            .map(|edge| (edge[1].as_str().unwrap_or_default(), edge[2].clone()))
            .collect::<Vec<_>>();
        let wanted = expected
            .iter()
            .map(|target| (*target, json!(backend)))
            .collect::<Vec<_>>();
        assert_eq!(found, wanted, "{source} in {edges:?}");
    }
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
    assert_relative_edges(&edges, "rust_analyzer");
    let inputs = semantic_inputs(&project)?;
    assert!(
        !inputs.contains_key("syntax_fallback_version"),
        "{inputs:?}"
    );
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
/// marked as syntax evidence, and a path names the module it reaches however
/// it is written, an ancestor or the crate root included; an impl block's
/// module, and what a method call or field access reaches, are not guessed.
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
    assert_relative_edges(&edges, "syntax_fallback");
    let inputs = semantic_inputs(&project)?;
    assert_eq!(inputs["syntax_fallback_version"], 2, "{inputs:?}");
    assert_eq!(inputs["resolved_count"], 0, "{inputs:?}");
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

/// A library whose `user` reaches `span` only through `.line()`, a method
/// of an impl block compiled under a cfg its build script sets: without
/// build scripts the analyzer cannot see it, as with proc-macro2's span
/// positions.
fn build_script_fixture() -> anyhow::Result<Project> {
    let lib = "pub mod span;\npub mod user;\n\npub fn make() -> span::Span {\n    span::Span\n}\n";
    let project = Project::library("generated", lib)?;
    project
        .write(
            "rqlens.toml",
            "source_roots = ['src']\n[rust]\nidentity_resolution = 'auto'\nidentity_build_macros = 'heavy'\nidentity_timeout_seconds = 120\n",
        )?
        .write(
            "build.rs",
            "fn main() {\n    println!(\"cargo:rustc-check-cfg=cfg(build_ready)\");\n    println!(\"cargo:rustc-cfg=build_ready\");\n}\n",
        )?
        .write(
            "src/span.rs",
            "pub struct Span;\n\n#[cfg(build_ready)]\nimpl Span {\n    pub fn line(&self) -> usize {\n        1\n    }\n}\n",
        )?
        .write("src/user.rs", "pub fn line() -> usize {\n    crate::make().line()\n}\n")?;
    project.commit_all("initial")?;
    Ok(project)
}

/// Whether the locality evidence, which reads only the sources and their
/// dependency graph, is complete.
fn locality_complete(project: &Project) -> anyhow::Result<bool> {
    let row = project.row("SELECT complete FROM artifact WHERE tool = 'locality'")?;
    Ok(row["complete"] == 1 || row["complete"] == true)
}

/// A method call the analyzer cannot resolve while the project's build
/// scripts and procedural macros are not built is published, but leaves the
/// evidence complete; a heavy pass builds them and resolves it. Neither
/// pass reuses the other's evidence.
#[test]
fn members_unresolved_without_macros_are_weaker_gaps() -> anyhow::Result<()> {
    let mut version = Command::new("rust-analyzer");
    if version.arg("--version").output().is_err() {
        return Ok(());
    }
    let project = build_script_fixture()?;
    project.run(&["measure", "locality", "map"])?;
    let light = semantic_inputs(&project)?;
    assert!(locality_complete(&project)?, "{light:?}");
    assert_eq!(light["unresolved_count"], 1, "{light:?}");
    assert_eq!(light["unresolved_without_macros_count"], 1, "{light:?}");
    assert_eq!(light["macros_built"], 0, "{light:?}");
    let sites = light["unresolved_without_macros"]
        .as_str()
        .unwrap_or_default();
    assert!(sites.contains("src/user.rs:2:"), "{sites}");
    assert!(!edges(&project)?.iter().any(|edge| {
        edge[1]
            .as_str()
            .is_some_and(|target| target.ends_with("::span"))
    }));

    project.run(&["measure", "locality", "map", "--heavy"])?;
    let heavy = semantic_inputs(&project)?;
    assert!(locality_complete(&project)?, "{heavy:?}");
    assert_eq!(heavy["unresolved_count"], 0, "{heavy:?}");
    assert_eq!(heavy["macros_built"], 1, "{heavy:?}");
    // A build script makes the modules the library's and the script's.
    let symbols = project.row(
        "SELECT symbol_identities FROM map_edge WHERE source LIKE '%::user' AND target LIKE '%::span'",
    )?;
    let symbols = symbols["symbol_identities"].as_str().unwrap_or_default();
    assert!(symbols.ends_with("::span::line"), "{symbols}");

    // Evidence of the other pass is never reused: each pass replaces it.
    project.run(&["measure", "locality", "map"])?;
    let again = semantic_inputs(&project)?;
    assert_eq!(again["macros_built"], 0, "{again:?}");
    assert_eq!(again["unresolved_without_macros_count"], 1, "{again:?}");
    Ok(())
}

/// A path rust-analyzer finds no definition for makes the evidence partial,
/// and the evidence says where it is: its site and status are published
/// with an exact count, the gap names where to find them, and a resolution
/// restored from the semantic cache lists the same sites.
#[test]
fn unresolved_paths_are_published_with_their_sites() -> anyhow::Result<()> {
    let mut version = Command::new("rust-analyzer");
    if version.arg("--version").output().is_err() {
        return Ok(());
    }
    let lib = "pub mod span;\n\npub fn run() {\n    crate::span::missing();\n    crate::span::present();\n}\n";
    let project = Project::library("gapped", lib)?;
    project
        .write(
            "rqlens.toml",
            "source_roots = ['src']\n[rust]\nidentity_resolution = 'auto'\nidentity_timeout_seconds = 120\n",
        )?
        .write("src/span.rs", "pub fn present() {}\n")?;
    project.commit_all("initial")?;
    project.run(&["measure", "locality", "map"])?;
    let first = semantic_inputs(&project)?;
    assert!(!locality_complete(&project)?, "{first:?}");
    assert_eq!(first["unresolved_gap_count"], 1, "{first:?}");
    let sites = first["unresolved_gap_sites"].as_str().unwrap_or_default();
    assert_eq!(sites, "src/lib.rs:4:18 crate::span::missing (unresolved)");
    let gap = project.row(
        "SELECT detail FROM artifact_gap WHERE tool = 'locality' AND detail LIKE 'semantic identity%'",
    )?;
    let detail = gap["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("1 dependency references were not resolved")
            && detail.contains("semantic_identity.unresolved_gap_sites"),
        "{detail}"
    );

    project.run(&["measure", "locality", "map", "--no-reuse"])?;
    let again = semantic_inputs(&project)?;
    assert_eq!(again["unresolved_gap_sites"], first["unresolved_gap_sites"]);
    assert_eq!(again["unresolved_gap_count"], 1, "{again:?}");
    Ok(())
}

/// A local package the project depends on by path, but which is no member
/// of its workspace (the root has no `[workspace]`, so path dependencies are
/// not members), is resolved in its own project: there its tests see its
/// dev-dependencies, which the workspace depending on it does not resolve.
#[test]
fn tests_of_a_path_dependency_resolve_through_its_dev_dependencies() -> anyhow::Result<()> {
    let mut version = Command::new("rust-analyzer");
    if version.arg("--version").output().is_err() {
        return Ok(());
    }
    let project = Project::library("app", "pub fn run() -> usize {\n    dep::one()\n}\n")?;
    let package = |name: &str, extra: &str| {
        format!("[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2021'\n{extra}")
    };
    let probe = "pub struct Probe;\n\nimpl Probe {\n    pub fn size(&self) -> usize {\n        1\n    }\n}\n\npub fn make() -> Probe {\n    Probe\n}\n";
    project
        .write(
            "Cargo.toml",
            &package("app", "[dependencies]\ndep = { path = 'crates/dep' }\n"),
        )?
        .write(
            "rqlens.toml",
            "source_roots = ['src', 'crates']\n[rust]\nidentity_resolution = 'auto'\nidentity_timeout_seconds = 120\n",
        )?
        .write(
            "crates/dep/Cargo.toml",
            &package("dep", "[dev-dependencies]\nhelper = { path = '../helper' }\n"),
        )?
        .write(
            "crates/dep/src/lib.rs",
            "pub fn one() -> usize {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn sized() {\n        assert_eq!(helper::make().size(), 1);\n    }\n}\n",
        )?
        .write("crates/helper/Cargo.toml", &package("helper", ""))?
        .write("crates/helper/src/lib.rs", probe)?;
    project.commit_all("initial")?;
    project.run(&["measure", "locality", "map"])?;
    let inputs = semantic_inputs(&project)?;
    assert_eq!(inputs["unresolved_count"], 0, "{inputs:?}");
    assert!(locality_complete(&project)?, "{inputs:?}");
    let edges = edges(&project)?;
    assert!(
        edges.iter().any(|edge| {
            edge[0]
                .as_str()
                .is_some_and(|source| source.starts_with("dep::"))
                && edge[1]
                    .as_str()
                    .is_some_and(|target| target.starts_with("helper::"))
        }),
        "{edges:?}"
    );
    Ok(())
}
