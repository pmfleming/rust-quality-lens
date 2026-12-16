//! Which measured module a path names in the syntax fallback, which reads
//! the dependency graph from paths alone when rust-analyzer does not resolve
//! them ([`crate::semantic::SYNTAX_FALLBACK_VERSION`] identifies the rule).
use std::collections::{BTreeMap, HashMap};

use super::resolve_dependency;
use crate::facts::FileFacts;

/// The measured modules of one Cargo target, by key, and the key of its
/// crate root among them.
pub(super) struct TargetModules {
    keys: Vec<String>,
    root: Option<String>,
    /// The key a file mounted with `#[path]` has where it is mounted, by
    /// its own key, when they differ: `src/sarif_reporting_tests.rs`,
    /// mounted as `mod reporting_tests` in `sarif`, is
    /// `sarif::reporting_tests`. A file mounted in several places has none.
    mounted: BTreeMap<String, Option<String>>,
}

impl TargetModules {
    pub(super) fn new(scoped_facts: &[&FileFacts]) -> Self {
        let mut roots = scoped_facts.iter().filter(|fact| fact.is_crate_root);
        let root = roots.next().filter(|_| roots.next().is_none());
        let by_path = scoped_facts
            .iter()
            .map(|fact| (fact.path.as_str(), fact.module_key.as_str()))
            .collect::<HashMap<_, _>>();
        let mut mounted = BTreeMap::<String, Option<String>>::new();
        let files = scoped_facts
            .iter()
            .flat_map(|fact| &fact.graph.module_files);
        for file in files {
            let Some(own) = by_path.get(file.path.as_str()) else {
                continue;
            };
            if *own != file.module_key {
                let at = mounted.entry((*own).to_string());
                let at = at.or_insert_with(|| Some(file.module_key.clone()));
                if at.as_ref() != Some(&file.module_key) {
                    *at = None;
                }
            }
        }
        Self {
            keys: scoped_facts
                .iter()
                .map(|fact| fact.module_key.clone())
                .collect(),
            root: root.map(|fact| fact.module_key.clone()),
            mounted,
        }
    }

    /// The measured module whose key, or key where it is mounted, is
    /// `key`.
    fn measured(&self, key: &str) -> Option<String> {
        if self.keys.iter().any(|own| own == key) {
            return Some(key.to_string());
        }
        let mut mounts = self.mounted.iter();
        mounts
            .find(|(_, at)| at.as_deref() == Some(key))
            .map(|(own, _)| own.clone())
    }

    /// The module `raw` names when written in the inline module `inline` of
    /// the file of module `file`. A path from `crate`, `self` or `super`
    /// names the longest measured module prefix of the path it denotes, an
    /// ancestor of `file` included, or else the crate root, whose items have
    /// no module prefix; a file mounted with `#[path]` counts from where it
    /// is mounted. `crate`, `self` or `super` alone (a glob of one)
    /// names none, as the resolver is not asked for it, nor does `super` of
    /// the crate root. Other paths are read as by [`resolve_dependency`].
    pub(super) fn module_of(&self, raw: &str, file: &str, inline: &str) -> Option<String> {
        let segments = raw
            .trim()
            .trim_end_matches("::*")
            .split("::")
            .filter(|segment| !segment.is_empty())
            .collect::<Vec<_>>();
        let (&first, rest) = segments.split_first()?;
        if !matches!(first, "crate" | "self" | "super") {
            return resolve_dependency(raw, file, &self.keys);
        }
        if rest.is_empty() {
            return None;
        }
        let root = self.root_prefix();
        let mut path = if first == "crate" {
            root.clone()
        } else {
            self.scope(file, inline)
        };
        let ups = segments
            .iter()
            .take_while(|segment| **segment == "super")
            .count();
        if path.len() < root.len() + ups {
            return None;
        }
        path.truncate(path.len() - ups);
        path.extend(&segments[ups.max(1)..]);
        (root.len() + 1..=path.len())
            .rev()
            .find_map(|end| self.measured(&path[..end].join("::")))
            .or_else(|| self.root.clone())
    }

    /// The segments that start the key of every module below the crate
    /// root: none under `lib` and `main`, whose children have top-level
    /// keys, otherwise the root's own key.
    fn root_prefix(&self) -> Vec<&str> {
        match self.root.as_deref() {
            Some("lib" | "main") | None => Vec::new(),
            Some(root) => root.split("::").collect(),
        }
    }

    /// The key segments of the inline module `inline` of the file of
    /// module `file`, counted from where the file is mounted.
    fn scope<'s>(&'s self, file: &'s str, inline: &'s str) -> Vec<&'s str> {
        let mut scope = if self.root.as_deref() == Some(file) {
            self.root_prefix()
        } else {
            let at = self.mounted.get(file).and_then(Option::as_deref);
            at.unwrap_or(file).split("::").collect()
        };
        scope.extend(inline.split("::").filter(|segment| !segment.is_empty()));
        scope
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::TargetModules;
    use crate::facts::FileFacts;

    /// A file of module `key`, the crate root when `root`.
    pub(in crate::facts::graph) fn fact(key: &str, root: bool) -> FileFacts {
        let mut fact = FileFacts::test_fact(&format!("/src/{key}.rs"), key);
        fact.is_crate_root = root;
        fact
    }

    /// Asserts the module each `(raw, file, inline)` names among `facts`.
    fn assert_names(facts: &[FileFacts], cases: &[(&str, &str, &str, Option<&str>)]) {
        let modules = TargetModules::new(&facts.iter().collect::<Vec<_>>());
        for (raw, file, inline, expected) in cases {
            let found = modules.module_of(raw, file, inline);
            assert_eq!(found.as_deref(), *expected, "{raw} in {file} {inline}");
        }
    }

    fn service() -> Vec<FileFacts> {
        let others = ["domain", "service", "service::worker"].map(|key| fact(key, false));
        [fact("lib", true)].into_iter().chain(others).collect()
    }

    /// Without resolution a path from `crate`, `self` or `super` names the
    /// longest measured module prefix of what it denotes, a parent or the
    /// crate root included.
    #[test]
    fn relative_paths_name_parents_and_the_crate_root() {
        assert_names(
            &service(),
            &[
                ("super::Pair", "service::worker", "", Some("service")),
                ("super::super::Item", "service::worker", "", Some("lib")),
                ("super::super::*", "service::worker", "", Some("lib")),
                ("crate::Item", "service", "", Some("lib")),
                ("crate::domain::Thing", "service", "", Some("domain")),
                ("super::Item", "domain", "", Some("lib")),
                ("self::service::run", "lib", "", Some("service")),
                ("worker::run", "service", "", Some("service::worker")),
            ],
        );
    }

    /// `super::` counts from the inline module it is written in; a glob of
    /// `super` or `crate` alone, `super` of the crate root and an external
    /// path name nothing.
    #[test]
    fn relative_paths_count_from_inline_modules_and_stop_at_the_root() {
        assert_names(
            &service(),
            &[
                ("super::run", "service", "tests", Some("service")),
                (
                    "super::super::run",
                    "service::worker",
                    "tests",
                    Some("service"),
                ),
                ("super::*", "service", "", None),
                ("crate::*", "service", "", None),
                ("super::Item", "lib", "", None),
                ("super::super::Item", "domain", "", None),
                ("std::fmt::Write", "service", "", None),
            ],
        );
    }

    /// A file mounted with `#[path]` counts from where it is mounted.
    #[test]
    fn relative_paths_count_from_where_a_file_is_mounted() {
        let mut parent = fact("sarif", false);
        parent
            .graph
            .module_files
            .push(crate::facts::ModuleFileFact {
                module_key: "sarif::reporting_tests".into(),
                path: "/src/sarif_reporting_tests.rs".into(),
                test_code: true,
                test_only: true,
                documentation_hidden: false,
                documentation_test_scope: true,
                documentation_scope_unknown: false,
                cfg: None,
            });
        let file = "sarif_reporting_tests";
        assert_names(
            &[fact("main", true), parent, fact(file, false)],
            &[
                ("super::add_findings", file, "", Some("sarif")),
                ("self::helper", file, "", Some(file)),
                (
                    "crate::sarif::reporting_tests::helper",
                    file,
                    "",
                    Some(file),
                ),
            ],
        );
    }

    /// Below a crate root other than `lib` or `main`, keys start with the
    /// root's own.
    #[test]
    fn relative_paths_below_another_crate_root_start_from_its_key() {
        assert_names(
            &[fact("bin::tool", true), fact("bin::tool::args", false)],
            &[
                (
                    "self::args::parse",
                    "bin::tool",
                    "",
                    Some("bin::tool::args"),
                ),
                ("crate::VERSION", "bin::tool::args", "", Some("bin::tool")),
                ("super::VERSION", "bin::tool::args", "", Some("bin::tool")),
                ("super::VERSION", "bin::tool", "", None),
            ],
        );
    }
}
