use super::CodeClass::{self, ExternalTests, InlineTests, Project};
use crate::facts::{FileFacts, RunContext};
use crate::tool::MeasureTool;
use std::collections::BTreeMap;

/// A package with project code, inline tests in and beside a project file,
/// an integration test with a support module, a bench and an example.
const FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[package]\nname = 'classes'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n[features]\nx = []\n",
    ),
    (
        "src/lib.rs",
        "pub fn project() {}\n#[cfg(test)]\nmod tests;\n#[cfg(any(test, feature = \"x\"))]\npub fn shared() {}\n#[test]\nfn unit() {}\n#[cfg(test)]\nmod inline {\n    fn helper() {}\n}\nmod checks;\n",
    ),
    (
        "src/tests.rs",
        "fn sibling_helper() {}\n#[test]\nfn sibling() {}\n",
    ),
    ("src/checks.rs", "#![cfg(test)]\nfn checked() {}\n"),
    ("src/orphan.rs", "fn unmounted() {}\n"),
    ("tests/suite.rs", "mod support;\n#[test]\nfn suite() {}\n"),
    ("tests/support/mod.rs", "pub fn support() {}\n"),
    ("benches/bench.rs", "fn bench() {}\n"),
    ("examples/demo.rs", "fn main() {}\n"),
];

fn measured() -> anyhow::Result<(tempfile::TempDir, Vec<FileFacts>)> {
    let root = tempfile::tempdir()?;
    for (path, text) in FILES {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(root.path()))?;
        std::fs::write(path, text)?;
    }
    // Not UTF-8: the helper cannot read it.
    std::fs::write(root.path().join("src/unreadable.rs"), [0xff, 0xfe])?;
    let config = root.path().join("rqlens.toml");
    std::fs::write(
        &config,
        "source_roots = ['src', 'tests', 'benches', 'examples']\n",
    )?;
    let config = crate::config::LensConfig::load(Some(config))?;
    let context = RunContext::new(&config, &[MeasureTool::Hotspots])?;
    Ok((root, context.source_facts.to_vec()))
}

fn relative(root: &tempfile::TempDir, path: &str) -> String {
    let base = crate::util::normalize_slashes(crate::util::canonical_or_original(root.path()));
    let path = crate::util::normalize_slashes(crate::util::canonical_or_original(
        std::path::Path::new(path),
    ));
    path.strip_prefix(&format!("{base}/"))
        .unwrap_or(&path)
        .to_string()
}

#[test]
fn files_take_the_class_of_their_target_and_mounts() -> anyhow::Result<()> {
    let (root, facts) = measured()?;
    let classes = facts
        .iter()
        .map(|fact| (relative(&root, &fact.path), fact.code_class))
        .collect::<BTreeMap<_, _>>();
    let expected: BTreeMap<String, CodeClass> = [
        ("src/lib.rs", Project),
        ("src/tests.rs", InlineTests),
        ("src/checks.rs", InlineTests),
        ("src/orphan.rs", Project),
        ("src/unreadable.rs", Project),
        ("tests/suite.rs", ExternalTests),
        ("tests/support/mod.rs", ExternalTests),
        ("benches/bench.rs", ExternalTests),
        ("examples/demo.rs", ExternalTests),
    ]
    .into_iter()
    .map(|(path, class)| (path.to_string(), class))
    .collect();
    assert_eq!(classes, expected);
    Ok(())
}

#[test]
fn functions_in_a_project_file_take_the_class_of_their_lines() -> anyhow::Result<()> {
    let (root, facts) = measured()?;
    let Some(lib) = facts
        .iter()
        .find(|fact| relative(&root, &fact.path) == "src/lib.rs")
    else {
        anyhow::bail!("src/lib.rs was not measured");
    };
    let functions = lib
        .items
        .functions
        .iter()
        .map(|function| {
            let class = lib.class_of_lines(function.start_line, function.end_line);
            (function.name.as_str(), class)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        functions,
        [
            ("project", Project),
            // Compiled with the `x` feature alone, so project code.
            ("shared", Project),
            ("unit", InlineTests),
            ("helper", InlineTests),
        ]
    );
    // The file mixes both and is judged as one project file; the lines of
    // its test-only items, `mod tests;` among them, count as inline tests.
    assert_eq!(lib.nonblank_lines_of(InlineTests), 8);
    assert_eq!(
        lib.nonblank_lines_of(Project) + 8,
        lib.source.source_nonblank_line_count
    );
    assert_eq!(lib.nonblank_lines_of(ExternalTests), 0);
    Ok(())
}
