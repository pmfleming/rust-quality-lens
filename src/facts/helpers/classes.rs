//! The class of each measured file and line: project code, inline tests or
//! external tests. Metric limits judge the three classes separately.
//!
//! A file belongs to external tests when it is a Cargo test, bench or
//! example target, lies in its package's `tests/`, `benches/` or `examples/`
//! directory, or is mounted only by external-test files. It belongs to inline
//! tests when only test builds compile it: `#![cfg(test)]`, or every mount of
//! it is a test-only `mod` declaration (`#[cfg(test)] mod tests;`) or lies
//! in an inline-test file. Any other file is project code, including one
//! whose class cannot be established; inside it, the lines of items only test
//! builds compile (`#[test]` functions, `#[cfg(test)]` modules and items) are
//! inline tests. Anything a build without `test` can compile, such as
//! `#[cfg(any(test, feature = "x"))]`, is project code.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::DocumentationPaths;
use crate::config::LensConfig;
use crate::facts::{FileFacts, LineSpan, ModuleFileFact};
use crate::util::{canonical_or_original, resolve_project_path};

/// A class of code, strictest first.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CodeClass {
    /// Everything that is not test code.
    #[default]
    Project,
    /// Code a library or binary target compiles only in test builds.
    InlineTests,
    /// Cargo test, bench and example targets and the modules they mount.
    ExternalTests,
}

/// Each class's name, stored with evidence and used in configuration, and
/// its name in words, in the order of [`CodeClass::ALL`].
const NAMES: [(&str, &str); 3] = [
    ("project", "project code"),
    ("inline_tests", "inline tests"),
    ("external_tests", "external tests"),
];

impl CodeClass {
    /// Every class, strictest first.
    pub(crate) const ALL: [Self; 3] = [Self::Project, Self::InlineTests, Self::ExternalTests];

    /// The name stored with evidence and used in configuration.
    pub(crate) fn as_str(self) -> &'static str {
        NAMES[self as usize].0
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.as_str() == name)
    }

    /// The class in words.
    pub(crate) fn label(self) -> &'static str {
        NAMES[self as usize].1
    }
}

impl FileFacts {
    /// The class of lines `start..=end`: the file's own, or inline tests for
    /// lines of a project file that lie inside one test-only item.
    pub(crate) fn class_of_lines(&self, start: usize, end: usize) -> CodeClass {
        let inside = |span: &LineSpan| span.start_line <= start && end <= span.end_line;
        match self.code_class {
            CodeClass::Project if self.test_only_spans.iter().any(inside) => CodeClass::InlineTests,
            class => class,
        }
    }

    /// The file's nonblank source lines that belong to `class`.
    pub(crate) fn nonblank_lines_of(&self, class: CodeClass) -> usize {
        let total = self.source.source_nonblank_line_count;
        let inline = self.test_only_nonblank_line_count.min(total);
        match (self.code_class, class) {
            (CodeClass::Project, CodeClass::Project) => total - inline,
            (CodeClass::Project, CodeClass::InlineTests) => inline,
            (own, class) if own == class => total,
            _ => 0,
        }
    }
}

/// Sets every fact's `code_class`.
pub(super) fn mark(config: &LensConfig, facts: &mut [FileFacts], paths: &DocumentationPaths) {
    let roots = |keep: &dyn Fn(&FileFacts) -> bool| {
        let pairs = facts.iter().zip(&paths.facts);
        pairs
            .filter(|(fact, _)| keep(fact))
            .map(|(_, path)| path.as_str())
            .collect::<BTreeSet<_>>()
    };
    let crate_roots = roots(&|fact| matches!(fact.target_kind.as_str(), "lib" | "bin"));
    let external = closure(
        facts,
        paths,
        roots(&|fact| external_root(config, fact)),
        |_| false,
        &crate_roots,
    );
    let excluded = crate_roots.union(&external).copied().collect();
    let inline = closure(
        facts,
        paths,
        roots(&|fact| fact.test_only_file),
        |module| module.test_only,
        &excluded,
    );
    for (fact, path) in facts.iter_mut().zip(&paths.facts) {
        fact.code_class = if external.contains(path.as_str()) {
            CodeClass::ExternalTests
        } else if inline.contains(path.as_str()) {
            CodeClass::InlineTests
        } else {
            CodeClass::Project
        };
    }
}

/// A Cargo test, bench or example target, or a file in its package's
/// directory for them.
fn external_root(config: &LensConfig, fact: &FileFacts) -> bool {
    match fact.target_kind.as_str() {
        "test" | "bench" | "example" => true,
        "lib" | "bin" => false,
        _ => in_target_directory(config, &fact.path),
    }
}

fn in_target_directory(config: &LensConfig, path: &str) -> bool {
    let path = canonical_or_original(&resolve_project_path(
        PathBuf::from(path),
        &config.project_root,
    ));
    let package = crate::config::nearest_manifest(&path)
        .and_then(|manifest| manifest.parent().map(canonical_or_original));
    let first = package.and_then(|package| {
        let relative = path.strip_prefix(package).ok()?;
        let first = relative.components().next()?;
        first.as_os_str().to_str().map(str::to_string)
    });
    matches!(first.as_deref(), Some("tests" | "benches" | "examples"))
}

/// `set` and every file outside `excluded` whose every mount in the file set
/// lies in a file of the set or satisfies `qualifies`.
fn closure<'a>(
    facts: &[FileFacts],
    paths: &'a DocumentationPaths,
    mut set: BTreeSet<&'a str>,
    qualifies: impl Fn(&ModuleFileFact) -> bool,
    excluded: &BTreeSet<&'a str>,
) -> BTreeSet<&'a str> {
    loop {
        // Path -> whether every mount of it so far qualifies.
        let mut mounts = BTreeMap::<&str, bool>::new();
        for (fact, path, modules) in paths.mounts(facts) {
            let parent = set.contains(path);
            for (module, module_path) in fact.graph.module_files.iter().zip(modules) {
                let every = mounts.entry(module_path.as_str()).or_insert(true);
                *every &= parent || qualifies(module);
            }
        }
        let additions = mounts
            .into_iter()
            .filter(|(path, every)| *every && !set.contains(path) && !excluded.contains(path))
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        if additions.is_empty() {
            return set;
        }
        set.extend(additions);
    }
}

#[cfg(test)]
mod tests;
