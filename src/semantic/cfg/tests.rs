//! Evaluating `cfg` conditions for the measured target, and which files a
//! module declaration in inactive code leaves out.
use super::{Target, declared_features, inactive_files, mark_inactive, parse_cfgs};
use crate::facts::{Cfg, FileFacts, ModuleFileFact};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const LINUX: &str = "debug_assertions\npanic=\"unwind\"\ntarget_arch=\"x86_64\"\ntarget_env=\"gnu\"\ntarget_family=\"unix\"\ntarget_feature=\"sse2\"\ntarget_os=\"linux\"\nunix";

fn is(name: &str) -> Cfg {
    Cfg::Is(name.into())
}

fn equals(name: &str, value: &str) -> Cfg {
    Cfg::Equals(name.into(), value.into())
}

fn linux() -> Target {
    let lines = LINUX.lines().map(str::to_string).collect::<Vec<_>>();
    Target {
        rustc: Some(parse_cfgs(&lines)),
        features: BTreeMap::from([("pkg".into(), BTreeSet::from(["fast".into()]))]),
    }
}

/// What rustc reports decides target names, the package's features decide
/// `feature`, `test` is set; any other name is unknown.
#[test]
fn names_are_false_only_when_what_the_lens_knows_makes_them_false() {
    let target = linux();
    for (cfg, expected) in [
        (is("unix"), Some(true)),
        (is("windows"), Some(false)),
        (is("debug_assertions"), Some(true)),
        (is("test"), Some(true)),
        (is("custom_flag"), None),
        (is("doc"), None),
        (equals("target_os", "windows"), Some(false)),
        (equals("target_os", "linux"), Some(true)),
        (equals("panic", "abort"), Some(false)),
        (equals("target_has_atomic_load_store", "8"), None),
        (equals("feature", "fast"), Some(true)),
        (equals("feature", "absent"), Some(false)),
    ] {
        assert_eq!(target.holds(&cfg, "pkg"), expected, "{cfg}");
    }
    assert_eq!(target.holds(&equals("feature", "fast"), "other"), None);
    let unknown = Target {
        rustc: None,
        features: BTreeMap::new(),
    };
    assert_eq!(unknown.holds(&is("windows"), "pkg"), None);
    assert_eq!(unknown.holds(&is("test"), "pkg"), Some(true));
    let scope =
        "target_os = \"linux\", target_arch = \"x86_64\", target_env = \"gnu\"; all features; test";
    assert_eq!(linux().scope(), scope);
}

/// An unknown part decides a combination only when the known parts do not.
#[test]
fn combinations_are_decided_by_their_known_parts() {
    let target = linux();
    let custom = || is("custom_flag");
    for (cfg, expected) in [
        (Cfg::Not(Box::new(is("test"))), Some(false)),
        (Cfg::Not(Box::new(custom())), None),
        (Cfg::All(vec![is("windows"), custom()]), Some(false)),
        (Cfg::All(vec![is("unix"), custom()]), None),
        (Cfg::Any(vec![is("unix"), custom()]), Some(true)),
        (Cfg::Any(vec![is("windows"), custom()]), None),
        (Cfg::All(Vec::new()), Some(true)),
        (Cfg::Any(Vec::new()), Some(false)),
        (Cfg::Unparsed("version(\"1.80\")".into()), None),
    ] {
        assert_eq!(target.holds(&cfg, "pkg"), expected, "{cfg}");
    }
}

#[test]
fn conditions_are_shown_as_written() {
    let cfg = Cfg::Any(vec![
        Cfg::Not(Box::new(is("test"))),
        Cfg::All(vec![is("unix"), equals("feature", "absent")]),
        Cfg::Any(Vec::new()),
    ]);
    assert_eq!(
        cfg.to_string(),
        "any(not(test), all(unix, feature = \"absent\"), any())"
    );
}

/// A package's features are those its manifest declares and the implicit
/// feature of each optional dependency that no `dep:` entry names.
#[test]
fn package_features_include_implicit_optional_dependencies() {
    let package = json!({
        "features": {"default": ["fast"], "fast": [], "tls": ["dep:rustls"]},
        "dependencies": [
            {"name": "rustls", "optional": true},
            {"name": "serde", "optional": true},
            {"name": "json", "rename": "serde_json", "optional": true},
            {"name": "anyhow", "optional": false},
        ],
    });
    let expected = ["default", "fast", "serde", "serde_json", "tls"];
    assert_eq!(
        declared_features(&package),
        expected.map(String::from).into()
    );
}

fn declare(parent: &mut FileFacts, path: &str, cfg: Option<Cfg>) {
    parent.graph.module_files.push(ModuleFileFact {
        module_key: path.into(),
        path: path.into(),
        test_code: false,
        test_only: false,
        documentation_hidden: false,
        documentation_test_scope: false,
        documentation_scope_unknown: false,
        cfg,
    });
}

/// A file is left out when every declaration of it is in code the target
/// does not compile, or in a file left out; and so are its references.
#[test]
fn files_declared_only_in_inactive_code_are_inactive() {
    let root = Path::new("/nonexistent/project");
    let mut lib = FileFacts::test_fact("/nonexistent/project/src/lib.rs", "lib");
    lib.package_name = "pkg".into();
    declare(
        &mut lib,
        "/nonexistent/project/src/win.rs",
        Some(is("windows")),
    );
    declare(
        &mut lib,
        "/nonexistent/project/src/both.rs",
        Some(is("windows")),
    );
    declare(&mut lib, "/nonexistent/project/src/both.rs", None);
    declare(
        &mut lib,
        "/nonexistent/project/src/odd.rs",
        Some(is("custom_flag")),
    );
    let mut win = FileFacts::test_fact("/nonexistent/project/src/win.rs", "win");
    declare(&mut win, "/nonexistent/project/src/win/deep.rs", None);
    win.graph
        .dependency_references
        .push(crate::facts::DependencyReferenceFact {
            raw_path: "crate::both::run".into(),
            line: 1,
            column: 0,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        });
    let mut facts = vec![lib, win];
    let target = linux();
    let files = inactive_files(root, &facts, &target);
    let mut names = files
        .keys()
        .filter_map(|path| path.file_name()?.to_str())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["deep.rs", "win.rs"]);
    assert!(files.values().all(|condition| condition == "windows"));
    mark_inactive(root, &mut facts, &target);
    let reference = &facts[1].graph.dependency_references[0];
    assert_eq!(reference.inactive.as_deref(), Some("windows"));
}
