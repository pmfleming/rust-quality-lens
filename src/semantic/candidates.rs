//! Which dependency references need rust-analyzer: paths that may name a
//! module of the measured workspace rather than an external crate, and
//! method calls and field accesses whose name a method or field of the
//! workspace has.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::facts::{DependencyReferenceFact, FileFacts, NamedSite};

/// The references of each fact, in fact order, that need resolving: its
/// candidate paths, then its candidate method calls and field accesses,
/// leaving out those in code the measured target does not compile.
#[cfg(test)]
pub(super) fn semantic_candidates(facts: &[FileFacts]) -> Vec<Vec<DependencyReferenceFact>> {
    semantic_candidates_and_inactive(facts).0
}

/// The candidates of each fact, as `semantic_candidates` gives them, and how
/// many were left out as in code the target does not compile, by the
/// condition that excludes them.
pub(super) fn semantic_candidates_and_inactive(
    facts: &[FileFacts],
) -> (Vec<Vec<DependencyReferenceFact>>, BTreeMap<String, usize>) {
    let index = CandidateIndex::new(facts);
    let mut inactive = BTreeMap::<String, usize>::new();
    let candidates = facts
        .iter()
        .map(|fact| {
            let references = fact.graph.dependency_references.iter();
            let paths =
                references.filter(|reference| index.is_candidate(&reference.raw_path, fact));
            let all = paths.cloned().chain(index.member_candidates(fact));
            let (excluded, asked): (Vec<_>, Vec<_>) =
                all.partition(|candidate| candidate.inactive.is_some());
            for condition in excluded
                .into_iter()
                .filter_map(|candidate| candidate.inactive)
            {
                *inactive.entry(condition).or_default() += 1;
            }
            asked
        })
        .collect();
    (candidates, inactive)
}

/// The module keys and library names of the measured files, looked up per
/// reference instead of scanning every file for each one, and the method
/// and field names the workspace declares.
struct CandidateIndex<'a> {
    /// (package, target, module key) of every file.
    module_keys: HashSet<(&'a str, &'a str, &'a str)>,
    /// (package, target, first segment of the module key) of every file.
    first_segments: HashSet<(&'a str, &'a str, &'a str)>,
    /// The (package, target) owners of each library target, by the name a
    /// path uses for it.
    libraries: HashMap<String, BTreeSet<(&'a str, &'a str)>>,
    /// Names of the methods of the workspace's impl blocks and traits.
    methods: HashSet<&'a str>,
    /// Names of the named fields of the workspace's structs, enum variants
    /// and unions.
    fields: HashSet<&'a str>,
}

impl<'a> CandidateIndex<'a> {
    fn new(facts: &'a [FileFacts]) -> Self {
        let mut index = Self {
            module_keys: HashSet::new(),
            first_segments: HashSet::new(),
            libraries: HashMap::new(),
            methods: HashSet::new(),
            fields: HashSet::new(),
        };
        for fact in facts {
            let owner = (fact.package_name.as_str(), fact.target_name.as_str());
            let first = fact.module_key.split("::").next().unwrap_or_default();
            index
                .module_keys
                .insert((owner.0, owner.1, fact.module_key.as_str()));
            index.first_segments.insert((owner.0, owner.1, first));
            if fact.target_kind == "lib" {
                let name = fact.target_name.replace('-', "_");
                index.libraries.entry(name).or_default().insert(owner);
            }
            index
                .methods
                .extend(fact.graph.declared_methods.iter().map(String::as_str));
            index
                .fields
                .extend(fact.graph.declared_fields.iter().map(String::as_str));
        }
        index
    }

    /// Whether `raw` may name a module of the workspace, directly or through
    /// a name the file imports from one: `flow::analyze` after
    /// `use super::flow` is resolved like `super::flow::analyze`.
    fn is_candidate(&self, raw: &str, source: &FileFacts) -> bool {
        let trimmed = raw.trim_start_matches("::").trim_end_matches("::*");
        if matches!(trimmed, "crate" | "self" | "super") {
            return false;
        }
        if self.names_workspace(trimmed, source) {
            return true;
        }
        let first = raw.split("::").next().unwrap_or_default();
        let imports = source.graph.imported_names.iter();
        imports
            .filter(|import| import.name == first)
            .any(|import| self.names_workspace(&import.path, source))
    }

    /// The method calls and field accesses of `source` whose name a method
    /// or field of the workspace has, as references at the name: `.name()`
    /// for a call, `.name` for a field. A name the workspace does not
    /// declare cannot reach it.
    fn member_candidates<'b>(
        &'b self,
        source: &'b FileFacts,
    ) -> impl Iterator<Item = DependencyReferenceFact> + 'b {
        let reference = |raw_path: String, site: &NamedSite| DependencyReferenceFact {
            raw_path,
            line: site.line,
            column: site.column,
            cfg: site.cfg.clone(),
            inline_module: String::new(),
            inactive: site.inactive.clone(),
        };
        let calls = source.graph.method_calls.iter();
        let calls = calls
            .filter(|site| self.methods.contains(site.name.as_str()))
            .map(move |site| reference(format!(".{}()", site.name), site));
        let fields = source.graph.field_accesses.iter();
        let fields = fields
            .filter(|site| self.fields.contains(site.name.as_str()))
            .map(move |site| reference(format!(".{}", site.name), site));
        calls.chain(fields)
    }

    /// Whether `raw`, read without the file's imports, may name a module of
    /// the workspace.
    fn names_workspace(&self, raw: &str, source: &FileFacts) -> bool {
        let first = raw.split("::").next().unwrap_or_default();
        if matches!(first, "crate" | "self" | "super") {
            return true;
        }
        let package = source.package_name.as_str();
        let target = source.target_name.as_str();
        let relative = format!("{}::{first}", source.module_key);
        let local_module = self
            .module_keys
            .contains(&(package, target, relative.as_str()))
            || self.first_segments.contains(&(package, target, first));
        // Another library target of the workspace; a library does not name itself.
        let workspace_library = self.libraries.get(first).is_some_and(|owners| {
            source.target_kind != "lib" || owners.iter().any(|owner| *owner != (package, target))
        });
        // A declared child may be physically shared across targets and therefore
        // have a different inventory module key. Ask the resolver, never guess its edge.
        local_module || workspace_library || source.graph.child_modules.contains(&relative)
    }
}

#[cfg(test)]
mod tests {
    use super::semantic_candidates;
    use crate::facts::{DependencyReferenceFact, FileFacts, ImportedName};

    fn fact(package: &str, target: &str, kind: &str, module_key: &str) -> FileFacts {
        let mut fact = FileFacts::test_fact(&format!("src/{module_key}.rs"), module_key);
        fact.package_name = package.into();
        fact.target_name = target.into();
        fact.target_kind = kind.into();
        fact
    }

    /// The rule the index answers, scanning every fact as resolution once
    /// did, and reading a path through the names the file imports.
    fn scanned(raw: &str, source: &FileFacts, facts: &[FileFacts]) -> bool {
        let trimmed = raw.trim_start_matches("::").trim_end_matches("::*");
        if matches!(trimmed, "crate" | "self" | "super") {
            return false;
        }
        let first = raw.split("::").next().unwrap_or_default();
        scanned_directly(trimmed, source, facts)
            || source
                .graph
                .imported_names
                .iter()
                .any(|import| import.name == first && scanned_directly(&import.path, source, facts))
    }

    fn scanned_directly(raw: &str, source: &FileFacts, facts: &[FileFacts]) -> bool {
        let first = raw.split("::").next().unwrap_or_default();
        if matches!(first, "crate" | "self" | "super") {
            return true;
        }
        let relative = format!("{}::{first}", source.module_key);
        let local_module = facts
            .iter()
            .filter(|fact| {
                fact.package_name == source.package_name && fact.target_name == source.target_name
            })
            .any(|fact| {
                fact.module_key == relative || fact.module_key.split("::").next() == Some(first)
            });
        let workspace_library = facts.iter().any(|fact| {
            fact.target_kind == "lib"
                && fact.target_name.replace('-', "_") == first
                && (fact.package_name != source.package_name
                    || fact.target_name != source.target_name
                    || fact.target_kind != source.target_kind)
        });
        local_module || workspace_library || source.graph.child_modules.contains(&relative)
    }

    /// Paths that are and are not candidates for the files of [`workspace`].
    const RAWS: [&str; 19] = [
        "flow::analyze",
        "Widget::make",
        "Map::new",
        "::flow::analyze",
        "crate",
        "self::x",
        "super::y",
        "::crate::z",
        "domain::model::Item",
        "domain::*",
        "hidden::Thing",
        "model::Item",
        "app::run",
        "tool_kit::shared::Helper",
        "tool-kit::x",
        "shared::Helper",
        "std::fmt",
        "serde::Serialize",
        "lib",
    ];

    /// Two packages with library and binary targets, each file referring to
    /// every path of [`RAWS`].
    fn workspace() -> Vec<FileFacts> {
        let mut facts = vec![
            fact("app", "app", "lib", "lib"),
            fact("app", "app", "lib", "domain"),
            fact("app", "app", "lib", "domain::model"),
            fact("app", "app", "bin", "main"),
            fact("app", "app-cli", "bin", "main"),
            fact("tools", "tool-kit", "lib", "lib"),
            fact("tools", "tool-kit", "lib", "shared"),
        ];
        facts[1].graph.child_modules.push("domain::hidden".into());
        let reference = |raw: &&str| DependencyReferenceFact {
            raw_path: (*raw).into(),
            line: 1,
            column: 0,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        };
        let import = |name: &str, path: &str| ImportedName {
            name: name.into(),
            path: path.into(),
            inline_module: String::new(),
        };
        for fact in &mut facts {
            fact.graph.dependency_references = RAWS.iter().map(reference).collect();
            fact.graph.imported_names = vec![
                import("flow", "super::flow"),
                import("Widget", "domain::model::Widget"),
                import("Map", "std::collections::HashMap"),
            ];
        }
        facts
    }

    /// A path through a name imported from the workspace is resolved; one
    /// through an external import, or rooted outside the crate, is not.
    #[test]
    fn paths_through_imported_workspace_names_are_candidates() {
        let facts = workspace();
        let selected = semantic_candidates(&facts);
        let library = raw_paths(selected[1].iter());
        assert!(library.contains(&"flow::analyze"));
        assert!(library.contains(&"Widget::make"));
        assert!(!library.contains(&"Map::new"));
        assert!(!library.contains(&"::flow::analyze"));
        let tool = raw_paths(selected[5].iter());
        assert!(tool.contains(&"flow::analyze"));
        assert!(!tool.contains(&"Widget::make"), "domain is not tool-kit's");
    }

    /// A method call or field access is resolved, at its name, when a
    /// method or named field of any measured file has that name, and after
    /// the file's paths.
    #[test]
    fn members_named_by_the_workspace_are_candidates_after_paths() {
        let mut facts = workspace();
        facts[2].graph.declared_methods = vec!["input_fingerprint".into()];
        facts[6].graph.declared_fields = vec!["project_root".into()];
        let site = |name: &str, column| crate::facts::NamedSite {
            name: name.into(),
            line: 3,
            column,
            cfg: None,
            inactive: None,
        };
        facts[3].graph.method_calls = vec![site("input_fingerprint", 9), site("len", 20)];
        facts[3].graph.field_accesses = vec![site("project_root", 30), site("other", 40)];
        let selected = semantic_candidates(&facts);
        let paths = semantic_candidates(&workspace())[3].len();
        assert_eq!(selected[3].len(), paths + 2);
        let members = &selected[3][paths..];
        assert_eq!(
            raw_paths(members.iter()),
            [".input_fingerprint()", ".project_root"]
        );
        assert_eq!((members[0].line, members[0].column), (3, 9));
        assert_eq!((members[1].line, members[1].column), (3, 30));
    }

    fn raw_paths<'a>(
        references: impl Iterator<Item = &'a DependencyReferenceFact>,
    ) -> Vec<&'a str> {
        references
            .map(|reference| reference.raw_path.as_str())
            .collect()
    }

    #[test]
    fn index_selects_what_a_scan_of_every_fact_selects() {
        let facts = workspace();
        let selected = semantic_candidates(&facts);
        for (fact, candidates) in facts.iter().zip(&selected) {
            let references = fact.graph.dependency_references.iter();
            let expected =
                references.filter(|reference| scanned(&reference.raw_path, fact, &facts));
            assert_eq!(raw_paths(candidates.iter()), raw_paths(expected));
        }
        let chosen = selected.iter().map(Vec::len).sum::<usize>();
        assert!(chosen > facts.len() && chosen < facts.len() * RAWS.len());
    }
}
