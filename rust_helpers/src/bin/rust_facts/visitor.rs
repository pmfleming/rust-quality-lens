//! The fact visitor's bookkeeping: findings, escapes, dependencies, tests
//! and per-function metrics.
use super::checks::{BodyChecks, Imports};
use super::complexity::{FunctionComplexity, NestedItems, StandardComplexity};
use super::references;
use super::syntax::{
    is_linkage_attribute, is_test_attribute, path_to_string, span_start_line, utf16_column,
};
use super::{
    DependencyReferenceFact, FactVisitor, FileFacts, FunctionFact, LineSpan, LocationFact,
    NamedSite, QualityFinding, TestFact,
};
use proc_macro2::Span;
use quote::ToTokens;
use rust_quality_lens_helpers::{
    halstead, module_key_for_path, normalize_path, qualify, safety_comments::Rationales,
};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, ItemFn};

impl FactVisitor {
    pub(super) fn new(path: &str, content: &str) -> Self {
        let source_line_count = content.lines().count();
        let source_nonblank_line_count = content
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim().starts_with("//"))
            .count();
        let source_comment_line_count = content
            .lines()
            .filter(|line| line.trim().starts_with("//"))
            .count();
        Self {
            path: normalize_path(path),
            module_key: module_key_for_path(path),
            rationales: Rationales::new(content),
            source_line_count,
            source_nonblank_line_count,
            source_comment_line_count,
            source_lines: content.lines().map(str::to_string).collect(),
            ..Self::default()
        }
    }

    /// Records the names `file`'s `use` declarations bind, which the calls
    /// of its bodies are read through, and the parts of it `cfg` attributes
    /// make conditional.
    pub(super) fn record_file_context(&mut self, file: &syn::File) {
        self.imports = Imports::of(file);
        self.cfg_regions = super::cfg::Regions::of(file);
    }

    /// The `cfg` conditions of the code at `position`.
    pub(super) fn conditions_at(
        &self,
        position: proc_macro2::LineColumn,
    ) -> Option<super::cfg::Cfg> {
        self.cfg_regions.at(position.line, position.column)
    }

    pub(super) fn into_facts(self) -> FileFacts {
        self.into_facts_with_status("ok".to_string())
    }

    pub(super) fn into_facts_with_status(mut self, parse_status: String) -> FileFacts {
        self.finish_positions();
        self.dependencies.sort();
        self.dependencies.dedup();
        self.dependency_references.sort_by(|left, right| {
            (&left.raw_path, left.line, left.column).cmp(&(
                &right.raw_path,
                right.line,
                right.column,
            ))
        });
        self.dependency_references.dedup_by(|left, right| {
            left.raw_path == right.raw_path
                && left.line == right.line
                && left.column == right.column
        });
        self.child_modules.sort();
        self.child_modules.dedup();
        self.imported_names = self.imports.names();
        self.declared_methods.sort();
        self.declared_methods.dedup();
        self.declared_fields.sort();
        self.declared_fields.dedup();
        self.module_files
            .sort_by(|a, b| a.module_key.cmp(&b.module_key));
        self.unsupported_patterns.sort();
        self.unsupported_patterns.dedup();
        self.type_identity_limitations.sort();
        self.type_identity_limitations.dedup();
        if parse_status != "ok" {
            self.crate_documentation_unknown = true;
            self.documentation_limitations
                .push("documentation inventory unavailable without a parsed file".into());
        }
        self.count_test_only_lines();
        self.syntax_backend = if parse_status == "ok" { "syn" } else { "text" }.to_string();
        self.parse_status = parse_status;
        self.source_metrics_available = true;
        self.source_lines = Vec::new();
        self.rationales = None;
        self.module_stack = Vec::new();
        self
    }

    /// Gives each dependency reference, method call and field access the
    /// `cfg` conditions of the code it is in, then restates its column,
    /// recorded in characters, in UTF-16 units, where the resolver is asked
    /// for it.
    fn finish_positions(&mut self) {
        let (regions, lines) = (&self.cfg_regions, &self.source_lines);
        for reference in &mut self.dependency_references {
            reference.cfg = regions.at(reference.line, reference.column);
            reference.column = utf16_column(lines, reference.line, reference.column);
        }
        for site in self.method_calls.iter_mut().chain(&mut self.field_accesses) {
            site.cfg = regions.at(site.line, site.column);
            site.column = utf16_column(lines, site.line, site.column);
        }
    }

    /// Merges nested and overlapping test-only spans, then counts the
    /// nonblank, non-comment lines they hold, as the file's source lines are
    /// counted.
    fn count_test_only_lines(&mut self) {
        self.test_only_spans
            .sort_by_key(|span| (span.start_line, span.end_line));
        let mut merged: Vec<LineSpan> = Vec::new();
        for span in self.test_only_spans.drain(..) {
            match merged.last_mut() {
                Some(last) if span.start_line <= last.end_line => {
                    last.end_line = last.end_line.max(span.end_line);
                }
                _ => merged.push(span),
            }
        }
        self.test_only_nonblank_line_count = merged
            .iter()
            .flat_map(|span| {
                let lines = self.source_lines.iter();
                lines
                    .skip(span.start_line.saturating_sub(1))
                    .take((span.end_line + 1).saturating_sub(span.start_line.max(1)))
            })
            .filter(|line| !line.trim().is_empty() && !line.trim().starts_with("//"))
            .count();
        self.test_only_spans = merged;
    }

    pub(super) fn bump_escape(&mut self, kind: &str, span: Span) {
        *self.escape_counts.entry(kind.to_string()).or_insert(0) += 1;
        self.escape_locations.push(LocationFact {
            kind: kind.to_string(),
            line: span_start_line(span),
        });
    }

    pub(super) fn record_finding(&mut self, rule_id: &str, kind: &str, span: Span, message: &str) {
        self.quality_findings.push(QualityFinding {
            rule_id: rule_id.to_string(),
            kind: kind.to_string(),
            line: span_start_line(span),
            message: message.to_string(),
            test_code: self.test_scope_depth > 0
                || self
                    .module_stack
                    .iter()
                    .any(|module| matches!(module.as_str(), "test" | "tests")),
        });
    }

    pub(super) fn has_safety_rationale(&mut self, span: Span) -> bool {
        // Unavailable comment extraction is partial evidence, not a proven defect.
        // It only matters where an unsafe operation needs a rationale.
        let Some(comments) = &self.rationales else {
            const REASON: &str = "Rust comment tokenizer unavailable or syntax unsupported; safety rationale association is unknown";
            if !self.safety_limitations.iter().any(|known| known == REASON) {
                self.safety_limitations.push(REASON.into());
            }
            return true;
        };
        comments.has_rationale(span)
    }

    pub(super) fn add_dependency_at(&mut self, path: String, span: Span) {
        if path.is_empty() {
            return;
        }
        let start = span.start();
        self.dependencies.push(path.clone());
        self.dependency_references.push(DependencyReferenceFact {
            raw_path: path,
            line: start.line,
            column: start.column,
            cfg: None,
            inline_module: self.module_stack.join("::"),
        });
    }

    pub(super) fn add_expression_dependency(&mut self, path: &syn::Path) {
        if let Some((path, span)) = references::expression_reference(path) {
            self.add_dependency_at(path, span);
        }
    }

    /// Records a macro call's path and the paths, method calls and field
    /// accesses in its arguments.
    pub(super) fn add_macro_dependencies(&mut self, mac: &syn::Macro) {
        let (path, span) = references::macro_reference(mac);
        self.add_dependency_at(path, span);
        let arguments = references::macro_arguments(mac);
        for (path, span) in arguments.references {
            self.add_dependency_at(path, span);
        }
        for site in arguments.method_calls {
            self.method_calls.push(NamedSite::at(site));
        }
        for site in arguments.field_accesses {
            self.field_accesses.push(NamedSite::at(site));
        }
    }

    /// Records that the macro at `path` may generate types or impls, unless
    /// it is `macro_rules!` or trusted to generate neither: one generating
    /// no items, or an item macro whose output is known.
    pub(super) fn note_type_macro(&mut self, path: &str, span: Span) {
        use rust_quality_lens_helpers::expansion::{trusted_item_macro, trusted_macro};
        let trusted =
            trusted_macro(path, &self.local_macros) || trusted_item_macro(path, &self.local_macros);
        if path != "macro_rules" && !trusted {
            self.type_identity_limitations.push(format!(
                "{}:{}: unexpanded macro {path}! may generate types or non-local implementations",
                self.path,
                span_start_line(span)
            ));
        }
    }

    pub(super) fn note_type_attribute(&mut self, attr: &Attribute) {
        use rust_quality_lens_helpers::expansion;
        let path = path_to_string(attr.path());
        if expansion::known_derive(attr)
            || expansion::test_cfg(attr)
            || expansion::inert_helper(&path)
        {
            return;
        }
        let reason = match path.as_str() {
            "cfg" | "cfg_attr" if self.type_neutral_depth > 0 => None,
            "cfg" | "cfg_attr" => Some("conditional type/impl scope requires cfg evaluation"),
            // Inert built-in attributes do not expand the item inventory. Do not
            // assume derive/test names resolve to built-ins rather than imports.
            "doc"
            | "repr"
            | "allow"
            | "expect"
            | "deny"
            | "forbid"
            | "deprecated"
            | "must_use"
            | "non_exhaustive"
            | "inline"
            | "cold"
            | "track_caller"
            | "no_mangle"
            | "export_name"
            | "link_name"
            | "link"
            | "unsafe"
            | "path"
            | "macro_use"
            | "macro_export"
            | "recursion_limit"
            | "automatically_derived" => None,
            _ => Some("attribute/derive expansion is not included in the type inventory"),
        };
        if let Some(reason) = reason {
            self.type_identity_limitations.push(format!(
                "{}:{}: {reason}: #[{path}]",
                self.path,
                span_start_line(attr.span())
            ));
        }
    }

    pub(super) fn scan_attr(&mut self, attr: &Attribute) {
        self.note_type_attribute(attr);
        let path = path_to_string(attr.path());
        let tokens = attr.meta.to_token_stream().to_string();
        if path == "repr" {
            self.bump_escape("repr_escape", attr.span());
        }
        if is_linkage_attribute(&path, &tokens) {
            self.bump_escape("linkage_escape", attr.span());
        }
        if matches!(path.as_str(), "allow" | "expect") {
            let kind = if tokens.contains("clippy") {
                "clippy_suppression"
            } else {
                "lint_suppression"
            };
            self.bump_escape(kind, attr.span());
        }
    }

    pub(super) fn maybe_record_test(&mut self, func: &ItemFn) {
        for attr in &func.attrs {
            let path = path_to_string(attr.path());
            if is_test_attribute(&path) {
                let checks = BodyChecks::of(&self.imports, &func.sig, &func.block);
                self.tests.push(TestFact {
                    name: func.sig.ident.to_string(),
                    qualified_name: self.qualified_test_name(&func.sig.ident.to_string()),
                    path: self.path.clone(),
                    line: span_start_line(attr.span()),
                    end_line: func.block.brace_token.span.close().end().line,
                    module_key: self.current_module_key(),
                    assertion_count: checks.check_count,
                    sut_call_count: checks.call_count,
                    ignored: func
                        .attrs
                        .iter()
                        .any(|attribute| path_to_string(attribute.path()) == "ignore"),
                    calls: checks.calls,
                    cfg: self.conditions_at(func.sig.ident.span().start()),
                });
                return;
            }
        }
    }

    pub(super) fn record_raw_memory_api(&mut self, name: &str, span: Span) {
        self.bump_escape("unsafe_api", span);
        self.record_finding(
            "rust.memory.raw-api",
            "raw-memory-api",
            span,
            &format!(
                "{name} uses an unchecked, uninitialized, dangling, or provenance-sensitive API"
            ),
        );
    }

    pub(super) fn current_module_key(&self) -> String {
        let base = if self.module_key == "lib" || self.module_key == "main" {
            String::new()
        } else {
            self.module_key.clone()
        };
        let mut parts = Vec::new();
        if !base.is_empty() {
            parts.push(base);
        }
        parts.extend(self.module_stack.iter().cloned());
        if parts.is_empty() {
            self.module_key.clone()
        } else {
            parts.join("::")
        }
    }

    pub(super) fn qualified_test_name(&self, name: &str) -> String {
        qualify(&self.module_stack, name)
    }

    pub(super) fn record_function_metrics(
        &mut self,
        name: String,
        qualified_name: String,
        signature: &syn::Signature,
        body: &syn::Block,
    ) {
        let mut complexity = FunctionComplexity {
            path_pressure: 1,
            ..FunctionComplexity::default()
        };
        complexity.visit_block(body);
        let mut standard_complexity = StandardComplexity {
            cyclomatic_complexity: 1,
            ..StandardComplexity::default()
        };
        standard_complexity.visit_block(body);
        let (halstead, nested_item_lines) = own_halstead(signature, body);
        let checks = BodyChecks::of(&self.imports, signature, body);
        let start_line = signature.fn_token.span.start().line;
        let end_line = body.brace_token.span.close().end().line;
        self.functions.push(FunctionFact {
            name,
            qualified_name,
            module_key: self.current_module_key(),
            path: self.path.clone(),
            start_line,
            end_line,
            source_line_count: LineSpan::own_line_count(start_line, end_line, &nested_item_lines),
            nested_item_lines,
            branch_pressure: complexity.branch_pressure,
            path_pressure: complexity.path_pressure,
            max_nesting_depth: complexity.max_nesting_depth,
            cyclomatic_complexity: standard_complexity.cyclomatic_complexity,
            cognitive_complexity: standard_complexity.cognitive_complexity,
            halstead: Some(halstead),
            check_count: checks.check_count,
            calls: checks.helper_calls(),
        });
    }
}

/// Halstead counts of a function's signature and body without the items
/// declared in its body, and the lines those items alone occupy.
fn own_halstead(
    signature: &syn::Signature,
    body: &syn::Block,
) -> (halstead::HalsteadMetrics, Vec<LineSpan>) {
    let tokens = quote::quote!(#signature #body);
    let nested = NestedItems::of(body);
    if nested.is_empty() {
        return (halstead::measure(&tokens), Vec::new());
    }
    let mut own_lines = std::collections::BTreeSet::new();
    let own = nested.own_tokens(tokens, &mut own_lines);
    (halstead::measure(&own), nested.item_lines(&own_lines))
}

impl NamedSite {
    /// The site of `name` at the start of `span`.
    pub(super) fn at((name, span): (String, Span)) -> Self {
        let start = span.start();
        Self {
            name,
            line: start.line,
            column: start.column,
            cfg: None,
        }
    }
}
