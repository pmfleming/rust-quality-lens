use crate::config::LensConfig;
use crate::semantic::{self, IdentityResolutionSummary};
use crate::tool::MeasureTool;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

mod cfg;
mod graph;
mod helpers;
pub(crate) use cfg::Cfg;
pub(crate) mod test_observation;
mod test_runner;
mod type_identity;
pub(crate) use type_identity::TypeImplIndex;

#[cfg(test)]
pub(crate) use graph::module_graph;
pub(crate) use graph::resolve_dependency;
pub(crate) use helpers::{CodeClass, ast_clone_facts_for_files};
pub(crate) use test_runner::{
    TestStatus, correctness_candidates, correctness_paths, test_statuses,
};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct FileFacts {
    pub(crate) path: String,
    pub(crate) module_key: String,
    #[serde(default)]
    pub(crate) module_id: String,
    #[serde(default)]
    pub(crate) package_name: String,
    #[serde(default)]
    pub(crate) target_name: String,
    #[serde(default)]
    pub(crate) identity_backend: String,
    #[serde(default)]
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: Option<String>,
    #[serde(default)]
    pub(crate) is_entrypoint: bool,
    #[serde(default)]
    pub(crate) is_crate_root: bool,
    pub(crate) parse_status: String,
    #[serde(default)]
    pub(crate) syntax_backend: String,
    #[serde(default)]
    pub(crate) syntax_error_count: usize,
    #[serde(default = "default_true")]
    pub(crate) source_metrics_available: bool,
    #[serde(flatten)]
    pub(crate) graph: FileGraphFacts,
    #[serde(flatten)]
    pub(crate) source: SourceMetrics,
    #[serde(flatten)]
    pub(crate) items: FileItems,
    #[serde(flatten)]
    pub(crate) escapes: EscapeFacts,
    /// The whole file compiles only in test builds (`#![cfg(test)]`).
    #[serde(default)]
    pub(crate) test_only_file: bool,
    /// Outermost items only test builds compile, in line order.
    #[serde(default)]
    pub(crate) test_only_spans: Vec<LineSpan>,
    /// Nonblank, non-comment lines inside `test_only_spans`.
    #[serde(default)]
    pub(crate) test_only_nonblank_line_count: usize,
    /// The file's class, set when its file set is annotated.
    #[serde(skip)]
    pub(crate) code_class: CodeClass,
}

/// Lines `start_line..=end_line` of a file.
#[derive(Clone, Copy, Debug, Deserialize)]
pub(crate) struct LineSpan {
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
}

#[cfg(test)]
impl FileFacts {
    pub(crate) fn test_fact(path: &str, module_key: &str) -> Self {
        Self {
            path: path.to_string(),
            module_key: module_key.to_string(),
            module_id: format!("test::shared::{module_key}"),
            package_name: "test".to_string(),
            target_name: "shared".to_string(),
            identity_backend: "test".to_string(),
            target_kind: "module".to_string(),
            entrypoint_kind: None,
            is_entrypoint: false,
            is_crate_root: false,
            parse_status: "ok".to_string(),
            syntax_backend: "syn".to_string(),
            syntax_error_count: 0,
            source_metrics_available: true,
            graph: FileGraphFacts::default(),
            source: SourceMetrics::default(),
            items: FileItems::default(),
            escapes: EscapeFacts::default(),
            test_only_file: false,
            test_only_spans: Vec::new(),
            test_only_nonblank_line_count: 0,
            code_class: CodeClass::Project,
        }
    }

    /// [`Self::test_fact`] in `target` of `package`, whose module id names both.
    pub(crate) fn target_fact(path: &str, module_key: &str, package: &str, target: &str) -> Self {
        let mut fact = Self::test_fact(path, module_key);
        fact.package_name = package.into();
        fact.target_name = target.into();
        fact.module_id = format!("{package}::{target}::{module_key}");
        fact
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct FileGraphFacts {
    pub(crate) dependencies: Vec<String>,
    #[serde(default)]
    pub(crate) dependency_references: Vec<DependencyReferenceFact>,
    #[serde(default)]
    pub(crate) resolved_dependencies: Vec<ResolvedDependencyFact>,
    /// The names the file's `use` declarations bind, with the full path
    /// each imports: a path starting with such a name is read through it.
    #[serde(default)]
    pub(crate) imported_names: Vec<ImportedName>,
    /// Method calls, at the method's name.
    #[serde(default)]
    pub(crate) method_calls: Vec<NamedSite>,
    /// Accesses of named fields, at the field's name.
    #[serde(default)]
    pub(crate) field_accesses: Vec<NamedSite>,
    /// Names of the methods the file's impl blocks and traits declare.
    #[serde(default)]
    pub(crate) declared_methods: Vec<String>,
    /// Names of the named fields of the file's structs, enum variants and
    /// unions.
    #[serde(default)]
    pub(crate) declared_fields: Vec<String>,
    pub(crate) child_modules: Vec<String>,
    #[serde(default)]
    pub(crate) module_files: Vec<ModuleFileFact>,
    pub(crate) unsupported_patterns: Vec<String>,
    pub(crate) public_api_count: usize,
    pub(crate) documentation_public_api_count: Option<usize>,
    pub(crate) documentation_documented_public_api_count: Option<usize>,
    pub(crate) documentation_production_public_api_count: Option<usize>,
    pub(crate) documentation_production_documented_public_api_count: Option<usize>,
    #[serde(default)]
    pub(crate) documentation_production_limitations: Vec<String>,
    #[serde(default)]
    pub(crate) documentation_test_scope: bool,
    #[serde(default)]
    pub(crate) documentation_scope_unknown: bool,
    #[serde(default)]
    pub(crate) documentation_cargo_roots: Vec<serde_json::Value>,
    #[serde(default)]
    pub(crate) documentation_mount_ambiguous: bool,
    #[serde(default)]
    pub(crate) has_crate_docs: bool,
    #[serde(default)]
    pub(crate) documentation_hidden: bool,
    #[serde(default)]
    pub(crate) crate_documentation_unknown: bool,
    #[serde(default)]
    pub(crate) documentation_limitations: Vec<String>,
    #[serde(default)]
    pub(crate) safety_limitations: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ModuleFileFact {
    pub(crate) module_key: String,
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) test_code: bool,
    /// Declared where only test builds compile it.
    #[serde(default)]
    pub(crate) test_only: bool,
    #[serde(default)]
    pub(crate) documentation_hidden: bool,
    #[serde(default)]
    pub(crate) documentation_test_scope: bool,
    #[serde(default)]
    pub(crate) documentation_scope_unknown: bool,
    /// The `cfg` conditions of the declaration, which the file is compiled
    /// under.
    #[serde(default)]
    pub(crate) cfg: Option<Cfg>,
}

/// A name written at a position of a file: a method call's or a field
/// access's name.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct NamedSite {
    pub(crate) name: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// The `cfg` conditions of the code it is in.
    #[serde(default)]
    pub(crate) cfg: Option<Cfg>,
    /// As [`DependencyReferenceFact::inactive`].
    #[serde(skip)]
    pub(crate) inactive: Option<String>,
}

/// A name a `use` declaration binds and the path it imports, as written.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ImportedName {
    pub(crate) name: String,
    pub(crate) path: String,
    /// The inline module the declaration is in, as `a::b` below the file's
    /// own module; empty at the file's top level.
    #[serde(default)]
    pub(crate) inline_module: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct DependencyReferenceFact {
    pub(crate) raw_path: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    /// The `cfg` conditions of the code it is in.
    #[serde(default)]
    pub(crate) cfg: Option<Cfg>,
    /// The inline module it is written in, as `a::b` below the file's own
    /// module; empty at the file's top level.
    #[serde(default)]
    pub(crate) inline_module: String,
    /// The condition, shown, under which it is in code the measured target
    /// does not compile; set by identity resolution.
    #[serde(skip)]
    pub(crate) inactive: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct ResolvedDependencyFact {
    pub(crate) raw_path: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) status: String,
    pub(crate) backend: String,
    pub(crate) target_path: Option<String>,
    pub(crate) target_module_id: Option<String>,
    pub(crate) target_module_key: Option<String>,
    pub(crate) symbol_identity: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct SourceMetrics {
    pub(crate) source_line_count: usize,
    pub(crate) source_nonblank_line_count: usize,
    pub(crate) source_comment_line_count: usize,
    pub(crate) function_count: usize,
    pub(crate) halstead: Option<HalsteadMetrics>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct HalsteadMetrics {
    pub(crate) distinct_operators: usize,
    pub(crate) total_operators: usize,
    pub(crate) distinct_operands: usize,
    pub(crate) total_operands: usize,
    pub(crate) vocabulary: usize,
    pub(crate) length: usize,
    pub(crate) volume: f64,
    pub(crate) difficulty: Option<f64>,
    pub(crate) effort: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct FileItems {
    pub(crate) type_identity_limitations: Vec<String>,
    pub(crate) macro_invocations: Option<Vec<MacroInvocation>>,
    pub(crate) types: Vec<TypeFact>,
    pub(crate) impls: Vec<ImplFact>,
    pub(crate) tests: Vec<TestFact>,
    #[serde(default)]
    pub(crate) functions: Vec<FunctionFact>,
    #[serde(default)]
    pub(crate) quality_findings: Vec<QualityFindingFact>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum MacroContext {
    Item,
    Impl,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MacroInvocation {
    pub(crate) kind: MacroContext,
    pub(crate) macro_path: String,
    pub(crate) module_key: String,
    pub(crate) line: usize,
    pub(crate) column_utf16: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct FunctionFact {
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) module_key: String,
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    /// Lines from `start_line` to `end_line`, less `nested_item_lines`.
    pub(crate) source_line_count: usize,
    /// Lines of items declared in the body (functions, impl blocks,
    /// modules, consts...) that hold none of this function's own code. They
    /// are measured with those items, not with this function.
    #[serde(default)]
    pub(crate) nested_item_lines: Vec<LineSpan>,
    pub(crate) branch_pressure: usize,
    pub(crate) path_pressure: usize,
    pub(crate) max_nesting_depth: usize,
    #[serde(default)]
    pub(crate) cyclomatic_complexity: usize,
    #[serde(default)]
    pub(crate) cognitive_complexity: usize,
    pub(crate) halstead: Option<HalsteadMetrics>,
    /// Checks in the body: assertion, snapshot and `ensure` macros and
    /// `assert_*` calls.
    #[serde(default)]
    pub(crate) check_count: usize,
    /// The distinct calls the body makes by path, when it has no check of
    /// its own.
    #[serde(default)]
    pub(crate) calls: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct EscapeFacts {
    pub(crate) escape_counts: BTreeMap<String, usize>,
    pub(crate) escape_locations: Vec<LocationFact>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TypeFact {
    pub(crate) type_name: String,
    pub(crate) qualified_name: String,
    pub(crate) module_key: String,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) kind: String,
    pub(crate) shape: String,
    pub(crate) field_count: usize,
    pub(crate) variant_count: usize,
    pub(crate) variant_field_count: usize,
    pub(crate) declaration_span: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ImplFact {
    pub(crate) type_name: String,
    #[serde(default)]
    pub(crate) qualified_type_name: String,
    pub(crate) module_key: String,
    pub(crate) path: String,
    pub(crate) method_count: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct TestFact {
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) path: String,
    pub(crate) line: usize,
    /// The line of the closing brace of the test's body.
    #[serde(default)]
    pub(crate) end_line: usize,
    #[serde(default)]
    pub(crate) module_key: String,
    #[serde(default)]
    pub(crate) assertion_count: usize,
    #[serde(default)]
    pub(crate) sut_call_count: usize,
    #[serde(default)]
    pub(crate) ignored: bool,
    /// The calls the body makes by path, as `qualifier::name` or `name`,
    /// repeats included.
    #[serde(default)]
    pub(crate) calls: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LocationFact {
    pub(crate) kind: String,
    pub(crate) line: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct QualityFindingFact {
    pub(crate) rule_id: String,
    pub(crate) kind: String,
    pub(crate) line: usize,
    pub(crate) message: String,
    pub(crate) test_code: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AstCloneFact {
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) file: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) node_count: usize,
    pub(crate) ast_hash: String,
}

#[derive(Clone)]
pub(crate) struct ModuleInfo {
    /// Collision-safe graph key. This is the Cargo-qualified module identity.
    pub(crate) key: String,
    /// Human-readable Rust module path within its package.
    pub(crate) module_key: String,
    pub(crate) package_name: String,
    pub(crate) target_name: String,
    pub(crate) identity_backend: String,
    pub(crate) path: PathBuf,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: Option<String>,
    pub(crate) is_entrypoint: bool,
    pub(crate) public_api_count: usize,
    pub(crate) source_nonblank_line_count: usize,
    /// `project`, `inline_tests` or `external_tests`.
    pub(crate) code_class: &'static str,
}

#[derive(Default)]
pub(crate) struct ModuleGraph {
    /// Unresolved references that make the graph's evidence partial: not
    /// those of the weaker class (`semantic::is_gap`).
    pub(crate) unresolved_references: usize,
    pub(crate) modules: BTreeMap<String, ModuleInfo>,
    pub(crate) dependencies: HashMap<String, HashSet<String>>,
    pub(crate) containment_dependencies: HashMap<String, HashSet<String>>,
    pub(crate) reverse_dependencies: HashMap<String, HashSet<String>>,
    pub(crate) dependency_provenance: HashMap<(String, String), BTreeSet<String>>,
    pub(crate) dependency_symbols: HashMap<(String, String), BTreeSet<String>>,
}

pub(crate) struct RunContext {
    pub(crate) snapshot: crate::measurement::InputSnapshot,
    pub(crate) source_files: Vec<PathBuf>,
    pub(crate) correctness_files: Vec<PathBuf>,
    graph: OnceLock<ModuleGraph>,
    type_impls: OnceLock<TypeImplIndex>,
    pub(crate) source_facts: Arc<[FileFacts]>,
    pub(crate) correctness_facts: Arc<[FileFacts]>,
    pub(crate) correctness_paths: Vec<String>,
    pub(crate) identity_resolution: IdentityResolutionSummary,
    /// The tools whose inputs were prepared.
    prepared: Vec<MeasureTool>,
    /// Where this run may take test observations from besides executing.
    pub(crate) tests: test_observation::TestSources,
}

impl RunContext {
    /// Whether this context holds what `tool` reads.
    pub(crate) fn prepared_for(&self, tool: &MeasureTool) -> bool {
        self.prepared.contains(tool)
    }

    pub(crate) fn type_impl_index(&self) -> &TypeImplIndex {
        self.type_impls
            .get_or_init(|| TypeImplIndex::new(&self.source_facts))
    }

    pub(crate) fn type_confidence(&self) -> serde_json::Value {
        self.type_impl_index().confidence(
            self.source_confidence(),
            self.snapshot.fingerprint["complete"] == true,
        )
    }

    pub(crate) fn semantic_confidence(
        &self,
        source: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let mut confidence: crate::measurement::MeasurementConfidence =
            serde_json::from_value(source)?;
        self.identity_resolution.apply_confidence(&mut confidence);
        Ok(serde_json::to_value(confidence)?)
    }

    pub(crate) fn module_graph(&self) -> &ModuleGraph {
        self.graph
            .get_or_init(|| graph::module_graph(&self.source_facts))
    }

    pub(crate) fn source_confidence(&self) -> serde_json::Value {
        crate::measurement::source_confidence_from_inventory(&self.source_files, &self.source_facts)
    }

    /// Public API documentation: what the documentation inventory could not decide.
    pub(crate) fn documentation_confidence(&self) -> serde_json::Value {
        documentation_limited(self.source_confidence(), &self.source_facts)
    }

    pub(crate) fn file_documentation_confidence(&self, fact: &FileFacts) -> serde_json::Value {
        let confidence = crate::measurement::source_confidence_from_inventory(
            &[std::path::PathBuf::from(&fact.path)],
            std::slice::from_ref(fact),
        );
        documentation_limited(confidence, std::slice::from_ref(fact))
    }

    /// Reliability and safety findings: only what the safety checks could not
    /// decide. Public documentation scope does not change whether a file
    /// calls `unwrap` or leaves an unsafe block without a rationale.
    pub(crate) fn safety_confidence(&self) -> serde_json::Value {
        let limitations = self.source_facts.iter().flat_map(|fact| {
            let path = &fact.path;
            let limits = &fact.graph.safety_limitations;
            limits.iter().map(move |reason| format!("{path}: {reason}"))
        });
        limited(self.source_confidence(), limitations, "authored_safety")
    }

    pub(crate) fn correctness_confidence(&self) -> serde_json::Value {
        crate::measurement::source_confidence_from_inventory(
            &self.correctness_files,
            &self.correctness_facts,
        )
    }

    pub(crate) fn new(config: &LensConfig, tools: &[MeasureTool]) -> Result<Self> {
        Self::prepare(
            config,
            crate::measurement::InputSnapshot::capture(config),
            tools,
        )
    }

    /// What `tools` read of the inputs `snapshot` describes: source facts,
    /// correctness facts, Cargo targets and semantic identity only when one
    /// of `tools` reads them.
    pub(crate) fn prepare(
        config: &LensConfig,
        snapshot: crate::measurement::InputSnapshot,
        tools: &[MeasureTool],
    ) -> Result<Self> {
        let source_files = crate::util::iter_rust_files(&config.source_roots);
        let needs_source_facts = tools.iter().any(MeasureTool::requires_source_facts);
        let needs_correctness_facts = tools.iter().any(MeasureTool::requires_correctness_facts);
        let candidates = if needs_correctness_facts {
            correctness_candidates(config)
        } else {
            Vec::new()
        };
        // Configuration loading prepared Cargo metadata (and Cargo.lock);
        // both fact sets share the target identities read from it.
        let targets =
            (needs_source_facts || needs_correctness_facts).then(|| helpers::cargo_targets(config));
        let mut extraction = targets
            .as_ref()
            .map(|targets| helpers::Extraction::new(config, targets));
        let mut source_facts = match extraction.as_mut() {
            Some(extraction) if needs_source_facts => {
                extract_source_facts(config, extraction, &source_files, &candidates)?
            }
            _ => Vec::new(),
        };
        let identity_resolution = resolve_identities(config, &snapshot, tools, &mut source_facts)?;
        let source_facts: Arc<[FileFacts]> = source_facts.into();
        let correctness = match extraction.as_mut() {
            Some(extraction) if needs_correctness_facts => {
                let sources = needs_source_facts.then_some((&source_files, &source_facts));
                Correctness::new(config, extraction, &candidates, sources)?
            }
            _ => Correctness::default(),
        };
        Ok(Self {
            snapshot,
            source_files,
            correctness_files: correctness.files,
            graph: OnceLock::new(),
            type_impls: OnceLock::new(),
            source_facts,
            correctness_facts: correctness.facts,
            correctness_paths: correctness.paths,
            identity_resolution,
            prepared: tools.to_vec(),
            tests: Default::default(),
        })
    }
}

/// The source facts, from one helper pass that also parses the correctness
/// candidates the sources do not already hold, named as the correctness set
/// will name them. Each set is annotated on its own.
fn extract_source_facts(
    config: &LensConfig,
    extraction: &mut helpers::Extraction,
    source_files: &[PathBuf],
    candidates: &[String],
) -> Result<Vec<FileFacts>> {
    let roots = config.source_roots.iter().chain(candidates).cloned();
    let files = crate::util::iter_rust_files(&roots.collect::<Vec<_>>());
    let mut extracting = crate::runs::phase("source-facts");
    extracting.detail(format!("{} files", files.len()));
    extraction.extract(&files)?;
    extraction.annotated(source_files)
}

/// The correctness inputs: their paths, Rust files and facts.
#[derive(Default)]
struct Correctness {
    paths: Vec<String>,
    files: Vec<PathBuf>,
    facts: Arc<[FileFacts]>,
}

impl Correctness {
    /// Shares the source facts, when there are any, if the file sets agree.
    fn new(
        config: &LensConfig,
        extraction: &mut helpers::Extraction,
        candidates: &[String],
        sources: Option<(&Vec<PathBuf>, &Arc<[FileFacts]>)>,
    ) -> Result<Self> {
        let source_facts = sources.map_or(&[][..], |(_, facts)| &facts[..]);
        let paths = correctness_paths(config, candidates, source_facts);
        let files = crate::util::iter_rust_files(&paths);
        let facts = match sources {
            Some((source_files, facts)) if *source_files == files => Arc::clone(facts),
            _ => extraction.annotated(&files)?.into(),
        };
        Ok(Self {
            paths,
            files,
            facts,
        })
    }
}

fn resolve_identities(
    config: &LensConfig,
    snapshot: &crate::measurement::InputSnapshot,
    tools: &[MeasureTool],
    source_facts: &mut [FileFacts],
) -> Result<IdentityResolutionSummary> {
    if tools.iter().any(MeasureTool::requires_semantic_identity) {
        return semantic::resolve(config, snapshot, source_facts);
    }
    let reference_count = source_facts
        .iter()
        .map(|fact| fact.graph.dependency_references.len())
        .sum();
    Ok(IdentityResolutionSummary::disabled(
        config.identity_resolution,
        reference_count,
    ))
}

/// `confidence` narrowed by the documentation inventory's own limitations.
fn documentation_limited(confidence: serde_json::Value, facts: &[FileFacts]) -> serde_json::Value {
    let limitations = facts.iter().flat_map(|fact| {
        let path = &fact.path;
        let counted = fact.graph.documentation_public_api_count.is_some()
            && fact
                .graph
                .documentation_documented_public_api_count
                .is_some();
        let uncounted =
            (!counted).then(|| format!("{path}: helper lacks documentation model v2 counts"));
        let limits = &fact.graph.documentation_limitations;
        limits
            .iter()
            .map(move |reason| format!("{path}: {reason}"))
            .chain(uncounted)
    });
    limited(confidence, limitations, "authored_documentation")
}

/// `confidence`, partial when there is any limitation, labelled with its scope.
fn limited(
    mut confidence: serde_json::Value,
    limitations: impl Iterator<Item = String>,
    scope: &str,
) -> serde_json::Value {
    let limitations = limitations.map(serde_json::Value::from).collect::<Vec<_>>();
    if !limitations.is_empty() {
        confidence["complete"] = false.into();
        confidence["partial"] = true.into();
        if let Some(unsupported) = confidence["unsupported_pattern"].as_array_mut() {
            unsupported.extend(limitations);
        }
    }
    confidence["confidence_scope"] = scope.into();
    confidence
}
