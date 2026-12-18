use rust_quality_lens_helpers::{
    exit_on_error, halstead, paths_argument, safety_comments::Rationales, write_json,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::Visit;

mod cfg;
mod checks;
mod complexity;
mod fallback;
mod items;
mod references;
mod syntax;
#[cfg(test)]
mod tests;
mod visitor;
mod walk;
use fallback::tree_sitter_fallback;
use syntax::failed_record;

// One representation for collection and finalized wire facts; traversal-only
// state is skipped by serialization and released when collection finishes.
type FileFacts = FactVisitor;

#[derive(Serialize)]
struct MacroInvocation {
    kind: String,
    macro_path: String,
    module_key: String,
    line: usize,
    column_utf16: usize,
}

#[derive(Serialize)]
struct TypeFact {
    type_name: String,
    qualified_name: String,
    module_key: String,
    path: String,
    line: usize,
    kind: String,
    shape: String,
    field_count: usize,
    variant_count: usize,
    variant_field_count: usize,
    declaration_span: usize,
}

#[derive(Serialize)]
struct ImplFact {
    type_name: String,
    qualified_type_name: String,
    module_key: String,
    path: String,
    method_count: usize,
}

#[derive(Serialize)]
struct TestFact {
    name: String,
    qualified_name: String,
    path: String,
    line: usize,
    /// The line of the closing brace of the test's body.
    end_line: usize,
    module_key: String,
    assertion_count: usize,
    sut_call_count: usize,
    ignored: bool,
    /// The calls the body makes by path, as `qualifier::name` or `name`, repeats
    /// included ([`checks`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    calls: Vec<String>,
    /// The `cfg` conditions of the code the test is in, its own attributes
    /// included ([`cfg`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    cfg: Option<cfg::Cfg>,
}

#[derive(Serialize)]
struct FunctionFact {
    name: String,
    qualified_name: String,
    module_key: String,
    path: String,
    start_line: usize,
    end_line: usize,
    /// Lines from `start_line` to `end_line`, less `nested_item_lines`.
    source_line_count: usize,
    /// Lines of items declared in the body that hold none of this function's
    /// own tokens: they belong to those items, not to this function.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    nested_item_lines: Vec<LineSpan>,
    branch_pressure: usize,
    path_pressure: usize,
    max_nesting_depth: usize,
    cyclomatic_complexity: usize,
    cognitive_complexity: usize,
    halstead: Option<halstead::HalsteadMetrics>,
    /// Checks in the body: assertion, snapshot and `ensure` macros and
    /// `assert_*` calls ([`checks`]).
    #[serde(skip_serializing_if = "is_zero")]
    check_count: usize,
    /// The distinct calls the body makes by path, when it has no check of
    /// its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    calls: Vec<String>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// A path the file writes, at its last segment: `line` from 1, `column` in
/// UTF-16 units from 0, as the resolver is asked.
#[derive(Serialize)]
struct DependencyReferenceFact {
    raw_path: String,
    line: usize,
    column: usize,
    /// The `cfg` conditions of the code it is in (see module `cfg`).
    #[serde(skip_serializing_if = "Option::is_none")]
    cfg: Option<cfg::Cfg>,
    /// The inline module it is written in, as `a::b` below the file's own
    /// module; empty at the file's top level. Its `super::` and `self::`
    /// are relative to that module.
    #[serde(skip_serializing_if = "String::is_empty")]
    inline_module: String,
}

/// A name written at a position of the file: a method call's or a named
/// field access's name, `line` from 1, `column` in UTF-16 units from 0.
#[derive(Serialize)]
struct NamedSite {
    name: String,
    line: usize,
    column: usize,
    /// The `cfg` conditions of the code it is in (see module `cfg`).
    #[serde(skip_serializing_if = "Option::is_none")]
    cfg: Option<cfg::Cfg>,
}

/// A name a `use` declaration of the file binds, and the full path it
/// imports as written.
#[derive(Serialize)]
struct ImportedName {
    name: String,
    path: String,
    /// The inline module the declaration is in, as `a::b` below the file's
    /// own module; empty at the file's top level.
    #[serde(skip_serializing_if = "String::is_empty")]
    inline_module: String,
}

#[derive(Serialize)]
struct ModuleFileFact {
    module_key: String,
    path: String,
    test_code: bool,
    /// Declared where only test builds compile it (`#[cfg(test)] mod x;`, or
    /// inside a test-only item or file).
    test_only: bool,
    documentation_hidden: bool,
    documentation_test_scope: bool,
    documentation_scope_unknown: bool,
    /// The `cfg` conditions of the declaration (see module `cfg`): the file is
    /// compiled under them.
    #[serde(skip_serializing_if = "Option::is_none")]
    cfg: Option<cfg::Cfg>,
}

/// Lines `start_line..=end_line` of the file.
#[derive(Clone, Copy, Serialize)]
struct LineSpan {
    start_line: usize,
    end_line: usize,
}

impl LineSpan {
    /// The runs of consecutive `lines`, in ascending order.
    fn runs(lines: BTreeSet<usize>) -> Vec<Self> {
        let mut spans: Vec<Self> = Vec::new();
        for line in lines {
            match spans.last_mut() {
                Some(span) if span.end_line + 1 == line => span.end_line = line,
                _ => spans.push(Self {
                    start_line: line,
                    end_line: line,
                }),
            }
        }
        spans
    }

    /// Lines `start_line..=end_line` less the lines of `nested` inside them.
    fn own_line_count(start_line: usize, end_line: usize, nested: &[Self]) -> usize {
        let nested = nested
            .iter()
            .map(|span| span.end_line + 1 - span.start_line)
            .sum::<usize>();
        (end_line.saturating_sub(start_line) + 1).saturating_sub(nested)
    }
}

#[derive(Serialize)]
struct LocationFact {
    kind: String,
    line: usize,
}

#[derive(Serialize)]
struct QualityFinding {
    rule_id: String,
    kind: String,
    line: usize,
    message: String,
    test_code: bool,
}

#[derive(Default, Serialize)]
struct FactVisitor {
    path: String,
    module_key: String,
    parse_status: String,
    syntax_backend: String,
    syntax_error_count: usize,
    source_metrics_available: bool,
    dependencies: Vec<String>,
    dependency_references: Vec<DependencyReferenceFact>,
    /// The names the file's `use` declarations bind, anywhere in the file.
    imported_names: Vec<ImportedName>,
    /// Method calls, at the method's name, in source order.
    method_calls: Vec<NamedSite>,
    /// Accesses of named fields, at the field's name, in source order.
    field_accesses: Vec<NamedSite>,
    /// Names of the methods the file's impl blocks and traits declare.
    declared_methods: Vec<String>,
    /// Names of the named fields of the file's structs, enum variants and
    /// unions.
    declared_fields: Vec<String>,
    child_modules: Vec<String>,
    module_files: Vec<ModuleFileFact>,
    unsupported_patterns: Vec<String>,
    type_identity_limitations: Vec<String>,
    /// Local `macro_rules!` names, which shadow trusted macro names.
    #[serde(skip)]
    local_macros: HashSet<String>,
    /// The names the file's `use` declarations bind.
    #[serde(skip)]
    imports: checks::Imports,
    #[serde(flatten)]
    lexical: rust_quality_lens_helpers::lexical::Scopes,
    macro_invocations: Vec<MacroInvocation>,
    #[serde(skip)]
    module_stack: Vec<String>,
    public_api_count: usize,
    documentation_public_api_count: usize,
    documentation_documented_public_api_count: usize,
    documentation_production_public_api_count: usize,
    documentation_production_documented_public_api_count: usize,
    documentation_production_limitations: Vec<String>,
    documentation_test_scope: bool,
    documentation_scope_unknown: bool,
    has_crate_docs: bool,
    documentation_hidden: bool,
    crate_documentation_unknown: bool,
    documentation_limitations: Vec<String>,
    safety_limitations: Vec<String>,
    /// The whole file compiles only in test builds (`#![cfg(test)]`).
    test_only_file: bool,
    /// Outermost items that compile only in test builds, in line order.
    test_only_spans: Vec<LineSpan>,
    /// Nonblank, non-comment lines inside `test_only_spans`.
    test_only_nonblank_line_count: usize,
    source_line_count: usize,
    source_nonblank_line_count: usize,
    source_comment_line_count: usize,
    function_count: usize,
    types: Vec<TypeFact>,
    impls: Vec<ImplFact>,
    tests: Vec<TestFact>,
    functions: Vec<FunctionFact>,
    halstead: Option<halstead::HalsteadMetrics>,
    escape_counts: BTreeMap<String, usize>,
    escape_locations: Vec<LocationFact>,
    quality_findings: Vec<QualityFinding>,
    #[serde(skip)]
    source_lines: Vec<String>,
    /// The parts of the file `cfg` attributes make conditional.
    #[serde(skip)]
    cfg_regions: cfg::Regions,
    #[serde(skip)]
    rationales: Option<Rationales>,
    #[serde(skip)]
    test_scope_depth: usize,
    /// How many test-only items enclose the visit.
    #[serde(skip)]
    test_only_depth: usize,
    #[serde(skip)]
    block_depth: usize,
    #[serde(skip)]
    documentation_hidden_depth: usize,
    #[serde(skip)]
    documentation_test_depth: usize,
    #[serde(skip)]
    documentation_unknown_depth: usize,
    /// Inside a free function that declares no types or impls, where `#[cfg]`
    /// cannot change the type inventory.
    #[serde(skip)]
    type_neutral_depth: usize,
    #[serde(skip)]
    is_cargo_crate_root: bool,
}

fn main() {
    exit_on_error(run);
}

fn cargo_crate_roots() -> Result<HashSet<PathBuf>, Box<dyn Error>> {
    let roots: Vec<PathBuf> = if let Some(path) = env::var_os("RQLENS_CRATE_ROOTS_FILE") {
        let path = PathBuf::from(path);
        let content = fs::read(&path).map_err(|error| {
            format!(
                "error reading crate roots file '{}': {error}",
                path.display()
            )
        })?;
        serde_json::from_slice(&content).map_err(|error| {
            format!(
                "error parsing crate roots file '{}': {error}",
                path.display()
            )
        })?
    } else {
        // Preserve direct helper callers that use the original environment input.
        env::var_os("RQLENS_CRATE_ROOTS")
            .map(|roots| env::split_paths(&roots).collect())
            .unwrap_or_default()
    };
    Ok(roots
        .into_iter()
        .map(|root| root.canonicalize().unwrap_or(root))
        .collect())
}

const USAGE: &str = "Usage: rust_facts <paths_file>
Set RQLENS_LEXICAL_SCOPES=1 to include each file's lexical_scopes records.";

fn run() -> Result<(), Box<dyn Error>> {
    let Some(paths) = paths_argument(USAGE)? else {
        return Ok(());
    };
    let crate_roots = cargo_crate_roots()?;
    // Lexical scope records are large and rqlens does not read them.
    let keep_scopes = env::var_os("RQLENS_LEXICAL_SCOPES").is_some_and(|value| value == "1");
    let results = paths
        .iter()
        .map(|path| {
            let mut facts = file_facts(path, &crate_roots);
            if !keep_scopes {
                facts.lexical.discard_records();
            }
            facts
        })
        .collect::<Vec<_>>();
    write_json(&results)
}

fn file_facts(path: &str, crate_roots: &HashSet<PathBuf>) -> FileFacts {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) => return failed_record(path, format!("read_error: {error}")),
    };
    let file = match syn::parse_file(&content) {
        Ok(file) => file,
        Err(error) => return tree_sitter_fallback(path, &content, &error.to_string()),
    };
    let mut visitor = FactVisitor::new(path, &content);
    visitor.is_cargo_crate_root = crate_roots.contains(
        &Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| path.into()),
    );
    visitor.visit_file(&file);
    visitor.into_facts()
}
