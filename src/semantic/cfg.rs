//! Code the measured target does not compile.
//!
//! rust-analyzer loads the workspace for one target, with every feature of
//! each package and `cfg(test)` set. A dependency reference in code whose
//! `cfg` condition is false there is not part of that program: it is not
//! asked of the analyzer, adds no edge, even through the syntax fallback,
//! and is no gap. The evidence says how many such references there were and
//! under which conditions, as a limit of its scope.
//!
//! Only what the lens can evaluate makes a condition false: the names
//! `rustc --print cfg` reports for the target (a name it prints with values
//! is false for any other value, and `unix`, `windows` and
//! `debug_assertions` are false when it does not print them), `feature =
//! "…"` against the package's features, and `test`, which the analyzer sets;
//! combined with `not`, `all` and `any`. Any other name, such as a cfg a
//! build script sets, is unknown, and so is a condition its known parts do
//! not decide: such a reference is asked like any other. A file whose every
//! module declaration is in code the target does not compile is not compiled
//! either. The facts helper records the conditions (`cfg.rs` there).
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::facts::{Cfg, FileFacts};

/// Names rustc reports only when they are set.
const FLAGS: [&str; 3] = ["unix", "windows", "debug_assertions"];

/// What the measured target compiles.
pub(super) struct Target {
    /// Each name `rustc --print cfg` reported, with its values (empty for a
    /// name without one); `None` when the target's cfgs are unknown.
    rustc: Option<BTreeMap<String, BTreeSet<String>>>,
    /// The features of each package by name, every one of which the
    /// analyzer enables; a package missing here has unknown features.
    features: BTreeMap<String, BTreeSet<String>>,
}

impl Target {
    /// The target rust-analyzer loads the workspace at `root` for, whose
    /// packages Cargo's `metadata` lists; `rustc` is asked within `timeout`.
    pub(super) fn of<'a>(
        root: &Path,
        timeout: Duration,
        metadata: impl Iterator<Item = &'a Value>,
    ) -> Self {
        Self {
            rustc: rustc_cfgs(root, timeout).map(|lines| parse_cfgs(&lines)),
            features: package_features(metadata),
        }
    }

    /// Whether `cfg` holds for this target in `package`; `None` when the
    /// lens cannot tell.
    pub(super) fn holds(&self, cfg: &Cfg, package: &str) -> Option<bool> {
        let each = |items: &[Cfg]| items.iter().map(|item| self.holds(item, package)).collect();
        match cfg {
            Cfg::Is(name) => self.is_set(name),
            Cfg::Equals(name, value) => self.has_value(name, value, package),
            Cfg::Not(inner) => self.holds(inner, package).map(|holds| !holds),
            Cfg::All(items) => decided_by(each(items), false),
            Cfg::Any(items) => decided_by(each(items), true),
            Cfg::Unparsed(_) => None,
        }
    }

    fn is_set(&self, name: &str) -> Option<bool> {
        if name == "test" {
            return Some(true);
        }
        let rustc = self.rustc.as_ref()?;
        if rustc.get(name).is_some_and(|values| values.contains("")) {
            return Some(true);
        }
        FLAGS.contains(&name).then_some(false)
    }

    fn has_value(&self, name: &str, value: &str, package: &str) -> Option<bool> {
        if name == "feature" {
            return self
                .features
                .get(package)
                .map(|enabled| enabled.contains(value));
        }
        let values = self.rustc.as_ref()?.get(name)?;
        Some(values.contains(value))
    }

    /// What the evidence's scope is: the target's operating system,
    /// architecture and environment as rustc reports them, every feature and
    /// `cfg(test)`.
    pub(super) fn scope(&self) -> String {
        let Some(rustc) = &self.rustc else {
            return "target cfgs unknown; all features; test".into();
        };
        let names = ["target_os", "target_arch", "target_env"].into_iter();
        let named = names.filter_map(|name| {
            let value = rustc.get(name)?.iter().next()?;
            Some(format!("{name} = {value:?}"))
        });
        format!(
            "{}; all features; test",
            named.collect::<Vec<_>>().join(", ")
        )
    }
}

/// `all` (`decisive` false) or `any` (`decisive` true) of `values`: decided
/// by one decisive value, otherwise known only when every value is.
fn decided_by(values: Vec<Option<bool>>, decisive: bool) -> Option<bool> {
    if values.contains(&Some(decisive)) {
        return Some(decisive);
    }
    values.iter().all(Option::is_some).then_some(!decisive)
}

/// `rustc --print cfg` lines for the target Cargo builds for, asked within
/// the identity timeout; `None` when it fails, or when flags in the
/// environment or Cargo's configuration may change the cfgs the analyzer
/// sees.
fn rustc_cfgs(root: &Path, timeout: Duration) -> Option<Vec<String>> {
    let build = cargo_build(root)?;
    let mut command = Command::new("rustc");
    command.args(["--print", "cfg"]);
    if let Some(target) = build.target {
        command.args(["--target", &target]);
    }
    let output = crate::command_runner::checked_output(command.current_dir(root), timeout);
    let output = output.ok()?.stdout;
    Some(output.lines().map(str::to_string).collect())
}

pub(super) fn parse_cfgs(lines: &[String]) -> BTreeMap<String, BTreeSet<String>> {
    let mut cfgs = BTreeMap::<String, BTreeSet<String>>::new();
    for line in lines.iter().map(|line| line.trim()) {
        let (name, value) = line.split_once('=').unwrap_or((line, ""));
        let value = value.trim_matches('"').to_string();
        cfgs.entry(name.to_string()).or_default().insert(value);
    }
    cfgs.remove("");
    cfgs
}

/// The build target Cargo is configured with, if any.
struct CargoBuild {
    target: Option<String>,
}

/// What Cargo's environment and configuration files (in the project's
/// directory and those above it, and in the Cargo home) say about the build
/// target; `None` when they set compiler flags, which can change the cfgs,
/// or several targets.
fn cargo_build(root: &Path) -> Option<CargoBuild> {
    let flags = [
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
    ];
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if flags.iter().any(|name| set(name)) {
        return None;
    }
    let mut target = std::env::var("CARGO_BUILD_TARGET").ok();
    for file in cargo_configuration_files(root) {
        let text = std::fs::read_to_string(&file).ok()?;
        let parsed = toml::from_str::<toml::Table>(&text).ok()?;
        let build = parsed.get("build");
        let targets = parsed.get("target").and_then(toml::Value::as_table);
        let per_target = targets.into_iter().flat_map(|targets| targets.values());
        let mut tables = build.into_iter().chain(per_target);
        if tables.any(|table| table.get("rustflags").is_some()) {
            return None;
        }
        // The nearest file naming a target decides, unless the environment did.
        if target.is_none()
            && let Some(named) = build.and_then(|build| build.get("target"))
        {
            target = Some(named.as_str()?.to_string());
        }
    }
    Some(CargoBuild { target })
}

/// Cargo's configuration files for `root`, nearest first.
fn cargo_configuration_files(root: &Path) -> Vec<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")));
    let directories = root.ancestors().map(|directory| directory.join(".cargo"));
    directories
        .chain(home)
        .flat_map(|directory| [directory.join("config.toml"), directory.join("config")])
        .filter(|path| path.is_file())
        .collect()
}

/// Each package's features: those its manifest declares and the implicit
/// feature of each optional dependency no `dep:` entry names. A name two
/// packages with different features share is left out, as unknown.
fn package_features<'a>(
    metadata: impl Iterator<Item = &'a Value>,
) -> BTreeMap<String, BTreeSet<String>> {
    let packages =
        metadata.flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten());
    let mut features = BTreeMap::<String, Option<BTreeSet<String>>>::new();
    for package in packages {
        let Some(name) = package["name"].as_str() else {
            continue;
        };
        let found = Some(declared_features(package));
        let known = features
            .entry(name.to_string())
            .or_insert_with(|| found.clone());
        if *known != found {
            *known = None;
        }
    }
    features
        .into_iter()
        .filter_map(|(name, features)| Some((name, features?)))
        .collect()
}

fn declared_features(package: &Value) -> BTreeSet<String> {
    let table = package["features"].as_object();
    let mut features = table
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    let entries = table
        .into_iter()
        .flatten()
        .flat_map(|(_, entries)| entries.as_array().into_iter().flatten());
    let explicit = entries
        .filter_map(|entry| entry.as_str()?.strip_prefix("dep:"))
        .collect::<BTreeSet<_>>();
    let dependencies = package["dependencies"].as_array().into_iter().flatten();
    let optional = dependencies
        .filter(|dependency| dependency["optional"] == true)
        .filter_map(|dependency| {
            dependency["rename"]
                .as_str()
                .or(dependency["name"].as_str())
        })
        .filter(|name| !explicit.contains(name))
        .map(str::to_string);
    features.extend(optional);
    features
}

/// Marks each reference and member site of `facts` that is in code `target`
/// does not compile with the condition that excludes it.
pub(super) fn mark_inactive(root: &Path, facts: &mut [FileFacts], target: &Target) {
    let files = inactive_files(root, facts, target);
    for fact in facts.iter_mut() {
        let package = fact.package_name.clone();
        let file = files.get(&path_key(root, &fact.path));
        let excluded = |cfg: &Option<Cfg>| excluded(target, &package, file, cfg.as_ref());
        for reference in &mut fact.graph.dependency_references {
            reference.inactive = excluded(&reference.cfg);
        }
        let graph = &mut fact.graph;
        for site in graph
            .method_calls
            .iter_mut()
            .chain(&mut graph.field_accesses)
        {
            site.inactive = excluded(&site.cfg);
        }
    }
}

/// The tests of `facts` in code `target` does not compile, by their path
/// and line, each with the condition that excludes it.
pub(super) fn inactive_tests(
    root: &Path,
    facts: &[FileFacts],
    target: &Target,
) -> BTreeMap<(String, usize), String> {
    let files = inactive_files(root, facts, target);
    let mut inactive = BTreeMap::new();
    for fact in facts {
        let file = files.get(&path_key(root, &fact.path));
        for test in &fact.items.tests {
            let package = &fact.package_name;
            if let Some(condition) = excluded(target, package, file, test.cfg.as_ref()) {
                inactive.insert((test.path.clone(), test.line), condition);
            }
        }
    }
    inactive
}

/// The condition that excludes code under `cfg` in `package` from what
/// `target` compiles, else the condition of its `file` when the target does
/// not compile that file; `None` when the code may be compiled.
fn excluded(
    target: &Target,
    package: &str,
    file: Option<&String>,
    cfg: Option<&Cfg>,
) -> Option<String> {
    let own = cfg.filter(|cfg| target.holds(cfg, package) == Some(false));
    own.map(ToString::to_string).or_else(|| file.cloned())
}

/// `path`, under `root` when relative, the way the file system names it.
fn path_key(root: &Path, path: impl AsRef<Path>) -> PathBuf {
    let path = root.join(path);
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// Each module file's declarations: the file declaring it, and the
/// condition of the declaration when the target does not compile it.
type Declarations = BTreeMap<PathBuf, Vec<(PathBuf, Option<String>)>>;

fn declarations(root: &Path, facts: &[FileFacts], target: &Target) -> Declarations {
    let mut declarations = Declarations::new();
    for fact in facts {
        let parent = path_key(root, &fact.path);
        for module in &fact.graph.module_files {
            let cfg = module.cfg.as_ref();
            let off = cfg.filter(|cfg| target.holds(cfg, &fact.package_name) == Some(false));
            let declaration = (parent.clone(), off.map(ToString::to_string));
            let file = declarations.entry(path_key(root, &module.path));
            file.or_default().push(declaration);
        }
    }
    declarations
}

/// The files of `facts` the target does not compile, each with the
/// condition of one of its module declarations: those whose every
/// declaration is in code the target does not compile, or in such a file.
fn inactive_files(root: &Path, facts: &[FileFacts], target: &Target) -> BTreeMap<PathBuf, String> {
    let declarations = declarations(root, facts, target);
    let mut inactive = BTreeMap::new();
    loop {
        let open = declarations
            .iter()
            .filter(|(path, _)| !inactive.contains_key(*path));
        let found = open.into_iter().find_map(|(path, declared)| {
            let off = |(parent, cfg): &(PathBuf, Option<String>)| {
                cfg.clone().or_else(|| inactive.get(parent).cloned())
            };
            let conditions = declared.iter().map(off).collect::<Option<Vec<_>>>()?;
            Some((path.clone(), conditions.into_iter().next()?))
        });
        let Some((path, condition)) = found else {
            return inactive;
        };
        inactive.insert(path, condition);
    }
}

#[cfg(test)]
mod tests;
