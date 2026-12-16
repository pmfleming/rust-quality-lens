use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use crate::facts::{FileFacts, ModuleGraph, ModuleInfo};
use crate::measurement::classify_module;

mod relative;
use relative::TargetModules;

impl ModuleInfo {
    pub(crate) fn layer(&self) -> &'static str {
        if self.is_entrypoint {
            "Entrypoint"
        } else {
            classify_module(&self.module_key)
        }
    }
}

impl ModuleGraph {
    /// Outbound and inbound dependencies, excluding a module's use of its own
    /// descendants: a facade that re-exports its children is not coupled to them.
    pub(crate) fn dependency_counts(&self, module: &str) -> (usize, usize) {
        let within = |ancestor: &str, descendant: &str| {
            descendant
                .strip_prefix(ancestor)
                .is_some_and(|rest| rest.starts_with("::"))
        };
        let count = |edges: Option<&HashSet<String>>, internal: &dyn Fn(&str) -> bool| {
            edges.map_or(0, |edges| {
                edges.iter().filter(|other| !internal(other)).count()
            })
        };
        (
            count(self.dependencies.get(module), &|target| {
                within(module, target)
            }),
            count(self.reverse_dependencies.get(module), &|source| {
                within(source, module)
            }),
        )
    }
}

pub(crate) fn module_graph(facts: &[FileFacts]) -> ModuleGraph {
    let modules = module_index(facts);
    let mut dependencies = HashMap::new();
    let mut containment_dependencies = HashMap::new();
    let mut dependency_provenance = HashMap::new();
    let mut dependency_symbols = HashMap::new();
    for fact in facts {
        record_containment(fact, &modules, &mut containment_dependencies);
        record_dependencies(
            fact,
            facts,
            &mut dependencies,
            &mut dependency_provenance,
            &mut dependency_symbols,
        );
    }
    let reverse_dependencies = reverse_index(&dependencies);
    ModuleGraph {
        unresolved_references: facts
            .iter()
            .flat_map(|fact| &fact.graph.resolved_dependencies)
            .filter(|dependency| crate::semantic::is_gap(&dependency.status))
            .count(),
        modules,
        dependencies,
        containment_dependencies,
        reverse_dependencies,
        dependency_provenance,
        dependency_symbols,
    }
}

fn module_index(facts: &[FileFacts]) -> BTreeMap<String, ModuleInfo> {
    // Do not create unqualified placeholders for unmeasured module declarations.
    facts
        .iter()
        .filter(|fact| fact.source_metrics_available)
        .map(|fact| {
            (
                fact.module_id.clone(),
                ModuleInfo {
                    key: fact.module_id.clone(),
                    module_key: fact.module_key.clone(),
                    package_name: fact.package_name.clone(),
                    target_name: fact.target_name.clone(),
                    identity_backend: fact.identity_backend.clone(),
                    path: PathBuf::from(&fact.path),
                    target_kind: fact.target_kind.clone(),
                    entrypoint_kind: fact.entrypoint_kind.clone(),
                    is_entrypoint: fact.is_entrypoint,
                    public_api_count: fact.graph.public_api_count,
                    source_nonblank_line_count: fact.source.source_nonblank_line_count,
                    code_class: fact.code_class.as_str(),
                },
            )
        })
        .collect()
}

fn record_containment(
    fact: &FileFacts,
    modules: &BTreeMap<String, ModuleInfo>,
    containment_dependencies: &mut HashMap<String, HashSet<String>>,
) {
    for child in &fact.graph.child_modules {
        let child_id = modules.values().find(|module| {
            module.package_name == fact.package_name
                && module.target_name == fact.target_name
                && module.module_key == *child
        });
        if let Some(child) = child_id.filter(|child| child.key != fact.module_id) {
            containment_dependencies
                .entry(fact.module_id.clone())
                .or_default()
                .insert(child.key.clone());
        }
    }
}

type EdgeProvenance = HashMap<(String, String), BTreeSet<String>>;

fn record_dependencies(
    fact: &FileFacts,
    facts: &[FileFacts],
    dependencies: &mut HashMap<String, HashSet<String>>,
    provenance: &mut EdgeProvenance,
    symbols: &mut EdgeProvenance,
) {
    let scoped_facts = facts
        .iter()
        .filter(|candidate| {
            candidate.package_name == fact.package_name && candidate.target_name == fact.target_name
        })
        .collect::<Vec<_>>();
    let entry = dependencies.entry(fact.module_id.clone()).or_default();
    let resolved = record_resolved_dependencies(fact, entry, provenance, symbols);
    record_syntax_dependencies(fact, &scoped_facts, &resolved, entry, provenance);
}

fn record_resolved_dependencies(
    fact: &FileFacts,
    edges: &mut HashSet<String>,
    provenance: &mut EdgeProvenance,
    symbols: &mut EdgeProvenance,
) -> HashSet<String> {
    let mut resolved_paths = HashSet::new();
    for resolved in &fact.graph.resolved_dependencies {
        resolved_paths.insert(resolved.raw_path.clone());
        let Some(target) = resolved.target_module_id.as_ref() else {
            continue;
        };
        if target == &fact.module_id {
            continue;
        }
        edges.insert(target.clone());
        let edge = (fact.module_id.clone(), target.clone());
        provenance
            .entry(edge.clone())
            .or_default()
            .insert(resolved.backend.clone());
        if let Some(symbol) = &resolved.symbol_identity {
            symbols.entry(edge).or_default().insert(symbol.clone());
        }
    }
    resolved_paths
}

fn record_syntax_dependencies(
    fact: &FileFacts,
    scoped_facts: &[&FileFacts],
    resolved: &HashSet<String>,
    edges: &mut HashSet<String>,
    provenance: &mut EdgeProvenance,
) {
    let modules = TargetModules::new(scoped_facts);
    for (raw, inline) in active_paths(fact)
        .into_iter()
        .filter(|(raw, _)| !resolved.contains(*raw))
    {
        let imported = through_import(raw, fact, inline);
        let (read, inline) = imported
            .as_ref()
            .map_or((raw, inline), |(read, module)| (read.as_str(), *module));
        let Some(target_key) = modules.module_of(read, &fact.module_key, inline) else {
            continue;
        };
        if target_key == fact.module_key {
            continue;
        }
        let Some(target) = scoped_facts
            .iter()
            .find(|candidate| candidate.module_key == target_key)
        else {
            continue;
        };
        edges.insert(target.module_id.clone());
        provenance
            .entry((fact.module_id.clone(), target.module_id.clone()))
            .or_default()
            .insert("syntax_fallback".to_string());
    }
}

/// The paths `fact` writes in code the measured target compiles, each with
/// the inline module it is written in (empty at the file's top level), once
/// per inline module. A path written only in code the target does not
/// compile is outside the measurement and adds no edge; one the facts give
/// without a position is read at the top level.
fn active_paths(fact: &FileFacts) -> BTreeSet<(&str, &str)> {
    let mut paths = BTreeSet::new();
    let mut placed = HashSet::new();
    for reference in &fact.graph.dependency_references {
        placed.insert(reference.raw_path.as_str());
        if reference.inactive.is_none() {
            paths.insert((
                reference.raw_path.as_str(),
                reference.inline_module.as_str(),
            ));
        }
    }
    let unplaced = fact.graph.dependencies.iter().map(String::as_str);
    paths.extend(
        unplaced
            .filter(|raw| !placed.contains(raw))
            .map(|raw| (raw, "")),
    );
    paths
}

/// `raw`, written in the inline module `inline`, read through the name it
/// imports as its first segment, with the inline module of that import:
/// `flow::analyze` after `use super::flow` is `super::flow::analyze`. The
/// import is `inline`'s or, when it binds no such name, the nearest
/// enclosing module's that does, as `use super::*` in an inline test module
/// brings in its parent's names; an import of a module nested in `inline`
/// binds nothing there. `None` when no such module imports the name, or it
/// imports it from several paths.
fn through_import<'f>(
    raw: &str,
    fact: &'f FileFacts,
    inline: &'f str,
) -> Option<(String, &'f str)> {
    let (first, rest) = raw
        .split_once("::")
        .map_or((raw, None), |(first, rest)| (first, Some(rest)));
    let mut scope = inline;
    loop {
        let mut paths = fact
            .graph
            .imported_names
            .iter()
            .filter(|import| import.name == first && import.inline_module == scope);
        if let Some(import) = paths.next() {
            let path = &import.path;
            let read = rest.map_or_else(|| path.clone(), |rest| format!("{path}::{rest}"));
            return paths.next().is_none().then_some((read, scope));
        }
        if scope.is_empty() {
            return None;
        }
        scope = scope.rsplit_once("::").map_or("", |(parent, _)| parent);
    }
}

fn reverse_index(
    dependencies: &HashMap<String, HashSet<String>>,
) -> HashMap<String, HashSet<String>> {
    let mut reverse_dependencies = HashMap::new();
    for (source, targets) in dependencies {
        for target in targets {
            reverse_dependencies
                .entry(target.clone())
                .or_insert_with(HashSet::new)
                .insert(source.clone());
        }
    }
    reverse_dependencies
}

/// The module `raw`, written in module `source_module`, names among
/// `modules`, as correctness reads the modules a test exercises: a `super::`
/// path never names `source_module` or one of its ancestors. The dependency
/// graph's syntax fallback reads relative paths with
/// [`TargetModules::module_of`] instead, and other paths as here.
pub(crate) fn resolve_dependency(
    raw: &str,
    source_module: &str,
    modules: &[String],
) -> Option<String> {
    let mut raw = raw.trim().trim_end_matches("::*").to_string();
    if raw.is_empty() {
        return None;
    }
    let mut relative_base = None;
    if let Some(stripped) = raw.strip_prefix("crate::") {
        raw = stripped.to_string();
    } else if let Some(stripped) = raw.strip_prefix("self::") {
        raw = format!("{source_module}::{stripped}");
    } else if raw.starts_with("super::") {
        relative_base = Some(source_module.to_string());
        raw = resolve_super_path(raw, source_module)?;
    } else if let Some(local) = dependency_prefix(&format!("{source_module}::{raw}"), modules, None)
        .filter(|local| local != source_module)
    {
        return Some(local);
    }
    dependency_prefix(&raw, modules, relative_base.as_deref())
}

fn resolve_super_path(mut raw: String, source_module: &str) -> Option<String> {
    let mut base = source_module.split("::").collect::<Vec<_>>();
    while let Some(rest) = raw.strip_prefix("super::") {
        base.pop()?;
        raw = rest.to_string();
    }
    base.push(&raw);
    Some(base.join("::"))
}

fn dependency_prefix(raw: &str, modules: &[String], relative_base: Option<&str>) -> Option<String> {
    let parts = raw
        .split("::")
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    for end in (1..=parts.len()).rev() {
        let candidate = parts[..end].join("::");
        if relative_base
            .is_some_and(|base| base == candidate || base.starts_with(&format!("{candidate}::")))
        {
            continue;
        }
        if modules.iter().any(|module| module == &candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::relative::tests::fact;
    use super::{module_graph, resolve_dependency};
    use crate::facts::FileFacts;

    #[test]
    fn a_facade_is_not_coupled_to_its_own_children() {
        let mut graph = super::ModuleGraph::default();
        let edge = |graph: &mut super::ModuleGraph, from: &str, to: &str| {
            graph
                .dependencies
                .entry(from.into())
                .or_default()
                .insert(to.into());
            graph
                .reverse_dependencies
                .entry(to.into())
                .or_default()
                .insert(from.into());
        };
        edge(&mut graph, "p::t::schema", "p::t::schema::hotspots");
        edge(&mut graph, "p::t::schema", "p::t::store");
        edge(&mut graph, "p::t::schema::hotspots", "p::t::schema");
        edge(&mut graph, "p::t::schemata", "p::t::schema");
        // The child is internal; the store and a similarly named sibling are not.
        assert_eq!(graph.dependency_counts("p::t::schema"), (1, 2));
        assert_eq!(graph.dependency_counts("p::t::schema::hotspots"), (1, 0));
    }

    #[test]
    fn dependency_resolution_handles_prefix_forms() {
        let modules = vec![
            "domain".to_string(),
            "domain::model".to_string(),
            "service".to_string(),
            "service::worker".to_string(),
        ];
        assert_eq!(
            resolve_dependency("crate::domain::model::Thing", "service", &modules),
            Some("domain::model".to_string())
        );
        assert_eq!(
            resolve_dependency("self::worker::run", "service", &modules),
            Some("service::worker".to_string())
        );
        assert_eq!(
            resolve_dependency("super::domain::model", "service::worker", &modules),
            None
        );
        assert_eq!(
            resolve_dependency("worker::run", "service", &modules),
            Some("service::worker".into())
        );
        assert_eq!(
            resolve_dependency(
                "super::super::domain::model::Thing",
                "service::worker",
                &modules
            ),
            Some("domain::model".into())
        );
        assert_eq!(
            resolve_dependency(
                "super::super::super::domain::model",
                "service::worker",
                &modules
            ),
            None
        );
    }

    /// Without resolution, a path is read through the name its file imports,
    /// and the edge says it came from syntax; a name imported from two paths
    /// is not guessed.
    #[test]
    fn syntax_fallback_reads_paths_through_imported_names() {
        let mut inventory = FileFacts::test_fact("/src/balance/inventory.rs", "balance::inventory");
        inventory.graph.dependencies = vec!["flow::analyze".into(), "twice::run".into()];
        let import = |name: &str, path: &str| crate::facts::ImportedName {
            name: name.into(),
            path: path.into(),
            inline_module: String::new(),
        };
        inventory.graph.imported_names = vec![
            import("flow", "super::flow"),
            import("twice", "crate::balance"),
            import("twice", "crate::report"),
        ];
        let facts = ["balance", "balance::flow", "report"]
            .map(|key| FileFacts::test_fact(&format!("/src/{key}.rs"), key));
        let mut all = facts.to_vec();
        all.push(inventory.clone());
        let graph = module_graph(&all);
        let flow = facts[1].module_id.clone();
        assert_eq!(
            graph.dependencies[&inventory.module_id],
            std::collections::HashSet::from([flow.clone()])
        );
        let provenance = &graph.dependency_provenance[&(inventory.module_id, flow)];
        assert_eq!(provenance.iter().collect::<Vec<_>>(), ["syntax_fallback"]);
    }

    /// The file of module `key` writing each `(path, inline module)` of
    /// `references` and importing each `(name, path, inline module)`.
    fn written(
        key: &str,
        references: &[(&str, &str)],
        imports: &[(&str, &str, &str)],
    ) -> FileFacts {
        let mut fact = fact(key, false);
        for (raw, inline) in references {
            fact.graph.dependencies.push((*raw).into());
            let reference = crate::facts::DependencyReferenceFact {
                raw_path: (*raw).into(),
                line: 1,
                column: 0,
                cfg: None,
                inline_module: (*inline).into(),
                inactive: None,
            };
            fact.graph.dependency_references.push(reference);
        }
        for (name, path, inline) in imports {
            fact.graph.imported_names.push(crate::facts::ImportedName {
                name: (*name).into(),
                path: (*path).into(),
                inline_module: (*inline).into(),
            });
        }
        fact
    }

    /// The modules `source` depends on without resolution, beside a crate
    /// root `lib` and modules `domain`, `audit`, `report` and `service`.
    fn fallback_targets(source: FileFacts) -> Vec<String> {
        let facts = ["domain", "audit", "report", "service"].map(|key| fact(key, false));
        let mut all = vec![fact("lib", true), source.clone()];
        all.extend(
            facts
                .into_iter()
                .filter(|fact| fact.module_key != source.module_key),
        );
        let graph = module_graph(&all);
        let mut targets = graph.dependencies[&source.module_id]
            .iter()
            .map(|id| id.replace("test::shared::", ""))
            .collect::<Vec<_>>();
        targets.sort();
        targets
    }

    /// A path in an inline module is read from that module, so `super::`
    /// there can name the file's own module, which is no edge.
    #[test]
    fn syntax_fallback_reads_relative_paths_from_their_inline_module() {
        let references = [
            ("super::helper", "tests"),
            ("super::super::super::audit::Thing", "tests::deeper"),
        ];
        let service = written("service", &references, &[]);
        assert_eq!(fallback_targets(service), ["audit"]);
    }

    /// A path read through an imported name reaches the parent like any
    /// other; a name is read through the import of its own module or an
    /// enclosing one, from that module, never through one of a module
    /// nested in it.
    #[test]
    fn syntax_fallback_reads_names_through_the_imports_in_scope() {
        let worker = written(
            "service::worker",
            &[("Pair::new", "")],
            &[("Pair", "super::Pair", "")],
        );
        assert_eq!(fallback_targets(worker), ["service"]);
        let references = [("Shared::new", "tests::deeper"), ("Local::new", "")];
        let imports = [
            ("Shared", "super::super::domain::Shared", "tests"),
            ("Local", "crate::report::Local", "tests"),
        ];
        let service = written("service", &references, &imports);
        assert_eq!(fallback_targets(service), ["domain"]);
    }

    #[test]
    fn containment_stays_in_its_cargo_target() {
        let mut parent = FileFacts::test_fact("/src/lib.rs", "lib");
        parent.graph.child_modules.push("child".into());
        let child = FileFacts::test_fact("/src/child.rs", "child");
        let mut other = child.clone();
        other.target_name = "another-target".into();
        other.module_id = "test::another-target::child".into();
        let graph = module_graph(&[parent.clone(), other, child.clone()]);
        assert_eq!(
            graph.containment_dependencies[&parent.module_id],
            std::collections::HashSet::from([child.module_id])
        );
    }
}
