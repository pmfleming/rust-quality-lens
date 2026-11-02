use proc_macro2::Span;
use quote::ToTokens;
use rust_quality_lens_helpers::{
    documentation::{Docs, Inventory},
    exit_on_error, halstead, module_key_for_path, normalize_path, qualify, read_paths_file,
    safety_comments::Rationales,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, BinOp, ExprBinary, ExprBreak, ExprCall, ExprClosure, ExprContinue, ExprIf,
    ExprMatch, ExprPath, ExprRawAddr, ExprTry, Fields, ForeignItem, ImplItem, ImplItemFn, Item,
    ItemEnum, ItemFn, ItemForeignMod, ItemImpl, ItemStatic, ItemStruct, ItemUse, ReturnType, Type,
    TypePath, UseTree,
};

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
    line: usize,
    method_count: usize,
}

#[derive(Serialize)]
struct TestFact {
    name: String,
    qualified_name: String,
    path: String,
    line: usize,
    attribute: String,
    module_key: String,
    assertion_count: usize,
    sut_call_count: usize,
    ignored: bool,
}

#[derive(Serialize)]
struct FunctionFact {
    name: String,
    qualified_name: String,
    module_key: String,
    path: String,
    start_line: usize,
    end_line: usize,
    source_line_count: usize,
    branch_pressure: usize,
    path_pressure: usize,
    max_nesting_depth: usize,
    cyclomatic_complexity: usize,
    cognitive_complexity: usize,
    halstead: Option<halstead::HalsteadMetrics>,
}

#[derive(Serialize)]
struct DependencyReferenceFact {
    raw_path: String,
    line: usize,
    column: usize,
}

#[derive(Serialize)]
struct ModuleFileFact {
    module_key: String,
    path: String,
    line: usize,
    test_code: bool,
    documentation_hidden: bool,
    documentation_test_scope: bool,
    documentation_scope_unknown: bool,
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
    target_kind: String,
    entrypoint_kind: Option<String>,
    is_entrypoint: bool,
    parse_status: String,
    syntax_backend: String,
    syntax_error_count: usize,
    source_metrics_available: bool,
    dependencies: Vec<String>,
    dependency_references: Vec<DependencyReferenceFact>,
    child_modules: Vec<String>,
    module_files: Vec<ModuleFileFact>,
    unsupported_patterns: Vec<String>,
    type_identity_limitations: Vec<String>,
    #[serde(flatten)]
    lexical: rust_quality_lens_helpers::lexical::Scopes,
    macro_invocations: Vec<MacroInvocation>,
    #[serde(skip)]
    module_stack: Vec<String>,
    public_api_count: usize,
    documented_public_api_count: usize,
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
    safety_comment_limitations: Vec<String>,
    has_inline_tests: bool,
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
    #[serde(skip)]
    rationales: Option<Rationales>,
    #[serde(skip)]
    test_scope_depth: usize,
    #[serde(skip)]
    block_depth: usize,
    #[serde(skip)]
    documentation_hidden_depth: usize,
    #[serde(skip)]
    documentation_test_depth: usize,
    #[serde(skip)]
    documentation_unknown_depth: usize,
    #[serde(skip)]
    is_cargo_crate_root: bool,
}

impl FactVisitor {
    fn new(path: &str, content: &str) -> Self {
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

    fn into_facts(self) -> FileFacts {
        self.into_facts_with_status("ok".to_string())
    }

    fn into_facts_with_status(mut self, parse_status: String) -> FileFacts {
        self.target_kind = target_kind_for_path(&self.path).to_string();
        self.entrypoint_kind = entrypoint_kind_for_path(&self.path).map(str::to_string);
        self.is_entrypoint = self.entrypoint_kind.is_some();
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
        self.syntax_backend = if parse_status == "ok" { "syn" } else { "text" }.to_string();
        self.parse_status = parse_status;
        self.source_metrics_available = true;
        self.source_lines = Vec::new();
        self.rationales = None;
        self.module_stack = Vec::new();
        self
    }

    fn bump_escape(&mut self, kind: &str, span: Span) {
        *self.escape_counts.entry(kind.to_string()).or_insert(0) += 1;
        self.escape_locations.push(LocationFact {
            kind: kind.to_string(),
            line: span_start_line(span),
        });
    }

    fn record_finding(&mut self, rule_id: &str, kind: &str, span: Span, message: &str) {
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

    // Preserve the v4 risk/clone model's item-only, visibility-based input.
    // Documentation v2 has a different denominator and must not recalibrate it.
    fn record_structural_public_api(&mut self, item: &Item) {
        let (vis, attrs) = match item {
            Item::Const(i) => (&i.vis, &i.attrs),
            Item::Enum(i) => (&i.vis, &i.attrs),
            Item::Fn(i) => (&i.vis, &i.attrs),
            Item::Mod(i) => (&i.vis, &i.attrs),
            Item::Static(i) => (&i.vis, &i.attrs),
            Item::Struct(i) => (&i.vis, &i.attrs),
            Item::Trait(i) => (&i.vis, &i.attrs),
            Item::Type(i) => (&i.vis, &i.attrs),
            Item::Union(i) => (&i.vis, &i.attrs),
            Item::Use(i) => (&i.vis, &i.attrs),
            _ => return,
        };
        if is_public(vis) {
            self.public_api_count += 1;
            self.documented_public_api_count +=
                usize::from(attrs.iter().any(|a| a.path().is_ident("doc")));
        }
    }

    fn has_safety_rationale(&self, span: Span) -> bool {
        // Unavailable comment extraction is partial evidence, not a proven defect.
        self.rationales
            .as_ref()
            .is_none_or(|comments| comments.has_rationale(span))
    }

    fn add_dependency_at(&mut self, path: String, span: Span) {
        if path.is_empty() {
            return;
        }
        let start = span.start();
        self.dependencies.push(path.clone());
        self.dependency_references.push(DependencyReferenceFact {
            raw_path: path,
            line: start.line,
            column: start.column,
        });
    }

    fn add_expression_dependency(&mut self, path: &syn::Path) {
        let first = path
            .segments
            .first()
            .map(|segment| segment.ident.to_string());
        if path.leading_colon.is_some()
            || path.segments.len() > 1
            || first
                .as_deref()
                .is_some_and(|name| matches!(name, "crate" | "self" | "super"))
        {
            let span = path
                .segments
                .last()
                .map_or_else(|| path.span(), |segment| segment.ident.span());
            self.add_dependency_at(path_to_string(path), span);
        }
    }

    fn note_type_macro(&mut self, path: &str, span: Span) {
        if path != "macro_rules" {
            self.type_identity_limitations.push(format!(
                "{}:{}: unexpanded macro {path}! may generate types or non-local implementations",
                self.path,
                span_start_line(span)
            ));
        }
    }

    fn note_type_attribute(&mut self, attr: &Attribute) {
        let path = path_to_string(attr.path());
        let reason = match path.as_str() {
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

    fn scan_attr(&mut self, attr: &Attribute) {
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
        self.has_inline_tests |= path == "cfg" && tokens.contains("test");
    }

    fn maybe_record_test(&mut self, func: &ItemFn) {
        for attr in &func.attrs {
            let path = path_to_string(attr.path());
            if is_test_attribute(&path) {
                let quality = test_body_quality(&func.block);
                self.tests.push(TestFact {
                    name: func.sig.ident.to_string(),
                    qualified_name: self.qualified_test_name(&func.sig.ident.to_string()),
                    path: self.path.clone(),
                    line: span_start_line(attr.span()),
                    attribute: path,
                    module_key: self.current_module_key(),
                    assertion_count: quality.assertion_count,
                    sut_call_count: quality.sut_call_count,
                    ignored: func
                        .attrs
                        .iter()
                        .any(|attribute| path_to_string(attribute.path()) == "ignore"),
                });
                self.has_inline_tests = true;
                return;
            }
        }
    }

    fn record_raw_memory_api(&mut self, name: &str, span: Span) {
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

    fn current_module_key(&self) -> String {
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

    fn qualified_test_name(&self, name: &str) -> String {
        qualify(&self.module_stack, name)
    }

    fn record_function_metrics(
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
        let start_line = signature.fn_token.span.start().line;
        let end_line = body.brace_token.span.close().end().line;
        self.functions.push(FunctionFact {
            name,
            qualified_name,
            module_key: self.current_module_key(),
            path: self.path.clone(),
            start_line,
            end_line,
            source_line_count: end_line.saturating_sub(start_line) + 1,
            branch_pressure: complexity.branch_pressure,
            path_pressure: complexity.path_pressure,
            max_nesting_depth: complexity.max_nesting_depth,
            cyclomatic_complexity: standard_complexity.cyclomatic_complexity,
            cognitive_complexity: standard_complexity.cognitive_complexity,
            halstead: Some(halstead::measure(&quote::quote!(#signature #body))),
        });
    }
}

#[derive(Default)]
struct TestBodyQuality {
    assertion_count: usize,
    sut_call_count: usize,
}

fn test_body_quality(body: &syn::Block) -> TestBodyQuality {
    let mut quality = TestBodyQuality::default();
    quality.visit_block(body);
    quality
}

impl<'ast> Visit<'ast> for TestBodyQuality {
    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        let name = path_to_string(&item.path);
        if name.contains("assert") || name.contains("snapshot") {
            self.assertion_count += 1;
            self.sut_call_count += usize::from(item.tokens.to_string().contains('('));
        } else {
            self.sut_call_count += 1;
        }
        visit::visit_macro(self, item);
    }

    fn visit_expr_call(&mut self, expression: &'ast ExprCall) {
        self.sut_call_count += 1;
        if let syn::Expr::Path(path) = expression.func.as_ref()
            && path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident.to_string().starts_with("assert_"))
        {
            self.assertion_count += 1;
        }
        visit::visit_expr_call(self, expression);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        self.sut_call_count += 1;
        visit::visit_expr_method_call(self, expression);
    }
}

#[derive(Default)]
struct FunctionComplexity {
    branch_pressure: usize,
    path_pressure: usize,
    nesting_depth: usize,
    max_nesting_depth: usize,
}

impl FunctionComplexity {
    fn enter_branch(&mut self, path_increment: usize) {
        self.branch_pressure += 1 + self.nesting_depth;
        self.path_pressure += path_increment;
        self.nesting_depth += 1;
        self.max_nesting_depth = self.max_nesting_depth.max(self.nesting_depth);
    }

    fn leave_branch(&mut self) {
        self.nesting_depth = self.nesting_depth.saturating_sub(1);
    }
}

impl<'ast> Visit<'ast> for FunctionComplexity {
    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        let pressure = match expression {
            syn::Expr::If(_) | syn::Expr::ForLoop(_) | syn::Expr::While(_) | syn::Expr::Loop(_) => {
                Some(1)
            }
            syn::Expr::Match(expr) => Some(expr.arms.len().saturating_sub(1).max(1)),
            _ => None,
        };
        if let Some(pressure) = pressure {
            self.enter_branch(pressure);
        }
        visit::visit_expr(self, expression);
        if pressure.is_some() {
            self.leave_branch();
        }
    }

    fn visit_expr_binary(&mut self, expression: &'ast ExprBinary) {
        if matches!(expression.op, BinOp::And(_) | BinOp::Or(_)) {
            self.branch_pressure += 1;
            self.path_pressure += 1;
        }
        visit::visit_expr_binary(self, expression);
    }

    fn visit_expr_try(&mut self, expression: &'ast ExprTry) {
        self.branch_pressure += 1;
        visit::visit_expr_try(self, expression);
    }
}

#[derive(Default)]
struct StandardComplexity {
    cyclomatic_complexity: usize,
    cognitive_complexity: usize,
    cognitive_nesting: usize,
    logical_expression_depth: usize,
    next_if_is_else_if: bool,
}

impl StandardComplexity {
    fn enter_cognitive_structure(&mut self) {
        self.cognitive_complexity += 1 + self.cognitive_nesting;
        self.cognitive_nesting += 1;
    }

    fn leave_cognitive_structure(&mut self) {
        self.cognitive_nesting = self.cognitive_nesting.saturating_sub(1);
    }

    fn logical_sequence_complexity(expression: &ExprBinary) -> usize {
        fn operators(expression: &syn::Expr, result: &mut Vec<bool>) {
            if let syn::Expr::Binary(binary) = expression
                && matches!(binary.op, BinOp::And(_) | BinOp::Or(_))
            {
                operators(&binary.left, result);
                result.push(matches!(binary.op, BinOp::And(_)));
                operators(&binary.right, result);
            }
        }

        let mut sequence = Vec::new();
        operators(&syn::Expr::Binary(expression.clone()), &mut sequence);
        sequence
            .windows(2)
            .filter(|pair| pair[0] != pair[1])
            .count()
            + usize::from(!sequence.is_empty())
    }
}

impl<'ast> Visit<'ast> for StandardComplexity {
    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if arm.guard.is_some() {
            self.cyclomatic_complexity += 1;
            self.cognitive_complexity += 1;
        }
        visit::visit_arm(self, arm);
    }

    fn visit_expr_if(&mut self, expression: &'ast ExprIf) {
        self.cyclomatic_complexity += 1;
        let is_else_if = std::mem::take(&mut self.next_if_is_else_if);
        if !is_else_if {
            self.enter_cognitive_structure();
        }

        self.visit_expr(&expression.cond);
        self.visit_block(&expression.then_branch);
        if let Some((_, alternative)) = &expression.else_branch {
            self.cognitive_complexity += 1;
            if matches!(alternative.as_ref(), syn::Expr::If(_)) {
                self.next_if_is_else_if = true;
            }
            self.visit_expr(alternative);
        }

        if !is_else_if {
            self.leave_cognitive_structure();
        }
    }

    fn visit_expr_match(&mut self, expression: &'ast ExprMatch) {
        self.cyclomatic_complexity += expression.arms.len();
        self.enter_cognitive_structure();
        visit::visit_expr_match(self, expression);
        self.leave_cognitive_structure();
    }

    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        let is_loop = matches!(
            expression,
            syn::Expr::ForLoop(_) | syn::Expr::While(_) | syn::Expr::Loop(_)
        );
        if is_loop {
            self.cyclomatic_complexity += 1;
            self.enter_cognitive_structure();
        }
        visit::visit_expr(self, expression);
        if is_loop {
            self.leave_cognitive_structure();
        }
    }

    fn visit_expr_binary(&mut self, expression: &'ast ExprBinary) {
        if matches!(expression.op, BinOp::And(_) | BinOp::Or(_)) {
            self.cyclomatic_complexity += 1;
            if self.logical_expression_depth == 0 {
                self.cognitive_complexity += Self::logical_sequence_complexity(expression);
            }
            self.logical_expression_depth += 1;
            visit::visit_expr_binary(self, expression);
            self.logical_expression_depth = self.logical_expression_depth.saturating_sub(1);
        } else {
            visit::visit_expr_binary(self, expression);
        }
    }

    fn visit_expr_try(&mut self, expression: &'ast ExprTry) {
        self.cyclomatic_complexity += 1;
        visit::visit_expr_try(self, expression);
    }

    fn visit_expr_closure(&mut self, expression: &'ast ExprClosure) {
        self.cognitive_nesting += 1;
        visit::visit_expr_closure(self, expression);
        self.cognitive_nesting = self.cognitive_nesting.saturating_sub(1);
    }

    fn visit_expr_break(&mut self, expression: &'ast ExprBreak) {
        self.cognitive_complexity += usize::from(expression.label.is_some());
        visit::visit_expr_break(self, expression);
    }

    fn visit_expr_continue(&mut self, expression: &'ast ExprContinue) {
        self.cognitive_complexity += usize::from(expression.label.is_some());
        visit::visit_expr_continue(self, expression);
    }
}

impl<'ast> Visit<'ast> for FactVisitor {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.scan_attr(attr);
        visit::visit_attribute(self, attr);
    }

    fn visit_file(&mut self, file: &'ast syn::File) {
        let docs = Inventory::collect(file);
        self.documentation_public_api_count = docs.public_api_count;
        self.documentation_documented_public_api_count = docs.documented_public_api_count;
        self.documentation_production_public_api_count = docs.production_public_api_count;
        self.documentation_production_documented_public_api_count =
            docs.production_documented_public_api_count;
        self.documentation_production_limitations = docs.production_documentation_limitations;
        self.documentation_test_scope = docs.documentation_test_scope;
        self.documentation_scope_unknown =
            rust_quality_lens_helpers::documentation::scope_unknown(&file.attrs);
        self.has_crate_docs = docs.has_crate_docs;
        self.documentation_hidden = docs.documentation_hidden;
        self.crate_documentation_unknown = docs.crate_documentation_unknown;
        self.documentation_limitations = docs.documentation_limitations;
        if self.rationales.is_none() {
            self.safety_comment_limitations.push("Rust comment tokenizer unavailable or syntax unsupported; safety rationale association is unknown".into());
        }
        self.halstead = Some(halstead::measure(file));
        self.lexical.enter(
            "module",
            file.span(),
            &self.current_module_key(),
            file.items.iter(),
        );
        visit::visit_file(self, file);
        self.lexical.leave();
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.block_depth += 1;
        self.lexical.enter(
            "block",
            block.span(),
            &self.current_module_key(),
            block.stmts.iter().filter_map(|stmt| match stmt {
                syn::Stmt::Item(item) => Some(item),
                _ => None,
            }),
        );
        visit::visit_block(self, block);
        self.lexical.leave();
        self.block_depth = self.block_depth.saturating_sub(1);
    }

    fn visit_impl_item_macro(&mut self, item: &'ast syn::ImplItemMacro) {
        self.note_unexpanded_macro(&item.mac, "impl");
        visit::visit_impl_item_macro(self, item);
    }

    fn visit_item(&mut self, i: &'ast Item) {
        self.record_structural_public_api(i);
        match i {
            Item::Enum(item) => self.record_enum(item),
            Item::Fn(item) => return self.visit_function_item(i, item),
            Item::ForeignMod(item) => self.record_foreign_mod(item),
            Item::Impl(item) => {
                self.lexical.enter(
                    "impl",
                    item.span(),
                    &self.current_module_key(),
                    std::iter::empty(),
                );
                self.lexical.generics(&item.generics);
                self.record_impl(item);
                visit::visit_item(self, i);
                self.lexical.leave();
                return;
            }
            Item::Macro(item) => self.record_item_macro(item),
            Item::Mod(item) => return self.visit_module_item(i, item),
            Item::Static(item) => self.record_static(item),
            Item::Struct(item) => self.record_struct(item),
            Item::Trait(item) => self.record_trait(item),
            Item::Union(item) => {
                self.bump_escape("union", item.union_token.span);
            }
            Item::Use(item) => self.record_use(item),
            _ => {}
        }
        visit::visit_item(self, i);
    }

    fn visit_impl_item_fn(&mut self, method: &'ast ImplItemFn) {
        self.lexical.enter(
            "method",
            method.span(),
            &self.current_module_key(),
            std::iter::empty(),
        );
        self.lexical.generics(&method.sig.generics);
        visit::visit_impl_item_fn(self, method);
        self.lexical.leave();
    }

    fn visit_expr_call(&mut self, i: &'ast ExprCall) {
        if let syn::Expr::Path(path) = i.func.as_ref() {
            if path_ends_with(&path.path, "transmute")
                || path_ends_with(&path.path, "transmute_copy")
            {
                self.bump_escape("transmute", path.path.span());
            }
            if let Some(name) = path
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string())
                && is_raw_memory_api(&name)
            {
                self.record_raw_memory_api(&name, path.path.span());
            }
            self.add_expression_dependency(&path.path);
        }
        visit::visit_expr_call(self, i);
    }

    fn visit_expr_path(&mut self, i: &'ast ExprPath) {
        self.add_expression_dependency(&i.path);
        visit::visit_expr_path(self, i);
    }

    fn visit_expr_raw_addr(&mut self, i: &'ast ExprRawAddr) {
        self.bump_escape("raw_borrow", i.and_token.span);
        visit::visit_expr_raw_addr(self, i);
    }

    fn visit_expr_unsafe(&mut self, i: &'ast syn::ExprUnsafe) {
        self.bump_escape("unsafe_block", i.unsafe_token.span);
        if !self.has_safety_rationale(i.unsafe_token.span) {
            self.record_finding(
                "rust.safety.undocumented-unsafe",
                "unsafe-block",
                i.unsafe_token.span,
                "unsafe block has no nearby SAFETY rationale",
            );
        }
        visit::visit_expr_unsafe(self, i);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        let method = expression.method.to_string();
        if is_raw_memory_api(&method) {
            self.record_raw_memory_api(&method, expression.method.span());
        }
        if matches!(method.as_str(), "unwrap" | "expect") {
            self.record_finding(
                &format!("rust.reliability.{method}"),
                "panic-path",
                expression.method.span(),
                &format!(
                    "{method} may panic; verify and document the invariant or propagate the error"
                ),
            );
        }
        visit::visit_expr_method_call(self, expression);
    }

    fn visit_macro(&mut self, i: &'ast syn::Macro) {
        let path = path_to_string(&i.path);
        self.note_type_macro(&path, i.path.span());
        self.add_dependency_at(
            path.clone(),
            i.path
                .segments
                .last()
                .map_or(i.path.span(), |segment| segment.ident.span()),
        );
        if path == "asm" || path == "global_asm" {
            self.bump_escape("asm_macro", i.path.span());
        }
        let macro_name = path.rsplit("::").next().unwrap_or(&path);
        if matches!(macro_name, "panic" | "todo" | "unimplemented") {
            self.record_finding(
                &format!("rust.reliability.{macro_name}"),
                "panic-path",
                i.path.span(),
                &format!("{macro_name}! introduces an explicit panic path"),
            );
        }
        visit::visit_macro(self, i);
    }

    fn visit_type_path(&mut self, i: &'ast TypePath) {
        let path = path_to_string(&i.path);
        if path_ends_with(&i.path, "MaybeUninit") {
            self.bump_escape("maybe_uninit", i.path.span());
        }
        if let Some(qself) = &i.qself
            && let Some(value) = type_dependency_string(&qself.ty)
        {
            self.add_dependency_at(value, qself.ty.span());
        }
        if i.path.leading_colon.is_some() || i.path.segments.len() > 1 {
            self.add_dependency_at(
                path,
                i.path
                    .segments
                    .last()
                    .map_or_else(|| i.path.span(), |segment| segment.ident.span()),
            );
        }
        visit::visit_type_path(self, i);
    }
}

impl FactVisitor {
    fn record_safety_contract(&mut self, attrs: &[Attribute], span: Span, kind: &str) {
        let docs = Docs::from_attrs(attrs);
        if docs.unknown {
            self.documentation_limitations.push(format!(
                "line {}: unsafe contract documentation requires conditional/nonliteral evaluation",
                span_start_line(span)
            ));
        } else if !docs.safety_section() {
            self.record_finding(
                "rust.safety.missing-safety-docs",
                kind,
                span,
                "unsafe API has no Markdown Safety heading with nonempty contract content",
            );
        }
    }

    fn visit_function_item(&mut self, item: &Item, function: &ItemFn) {
        self.lexical.enter(
            "function",
            function.span(),
            &self.current_module_key(),
            std::iter::empty(),
        );
        self.lexical.generics(&function.sig.generics);
        self.record_fn(function);
        let test_scope = has_test_attrs(&function.attrs);
        self.test_scope_depth += usize::from(test_scope);
        visit::visit_item(self, item);
        self.test_scope_depth = self
            .test_scope_depth
            .saturating_sub(usize::from(test_scope));
        self.lexical.leave();
    }

    fn visit_module_item(&mut self, item: &Item, module: &syn::ItemMod) {
        self.record_mod(module);
        if module.content.is_none() {
            visit::visit_item(self, item);
            return;
        }
        let test_scope = module.ident == "tests" || has_test_attrs(&module.attrs);
        self.test_scope_depth += usize::from(test_scope);
        self.module_stack.push(module.ident.to_string());
        let hidden = Docs::from_attrs(&module.attrs).hidden;
        self.documentation_hidden_depth += usize::from(hidden);
        let test_only = rust_quality_lens_helpers::documentation::test_only(&module.attrs);
        self.documentation_test_depth += usize::from(test_only);
        let unknown = rust_quality_lens_helpers::documentation::scope_unknown(&module.attrs);
        self.documentation_unknown_depth += usize::from(unknown);
        self.lexical.enter(
            "module",
            module.span(),
            &self.current_module_key(),
            module.content.iter().flat_map(|(_, items)| items),
        );
        visit::visit_item(self, item);
        self.lexical.leave();
        self.module_stack.pop();
        self.documentation_hidden_depth -= usize::from(hidden);
        self.documentation_test_depth -= usize::from(test_only);
        self.documentation_unknown_depth -= usize::from(unknown);
        self.test_scope_depth = self
            .test_scope_depth
            .saturating_sub(usize::from(test_scope));
    }

    fn record_trait(&mut self, item: &syn::ItemTrait) {
        if is_public(&item.vis) {
            for member in &item.items {
                if let syn::TraitItem::Fn(method) = member
                    && method.sig.unsafety.is_some()
                {
                    self.bump_escape("unsafe_fn", method.sig.fn_token.span);
                    self.record_safety_contract(
                        &method.attrs,
                        method.sig.fn_token.span,
                        "unsafe-trait-method",
                    );
                }
            }
        }
        if item.unsafety.is_none() {
            return;
        }
        self.bump_escape("unsafe_trait", item.trait_token.span);
        self.record_safety_contract(&item.attrs, item.trait_token.span, "unsafe-trait");
    }

    fn record_enum(&mut self, item: &ItemEnum) {
        let line = span_start_line(item.enum_token.span);
        let module_key = self.current_module_key();
        let variant_field_count = item
            .variants
            .iter()
            .map(|variant| match &variant.fields {
                Fields::Named(fields) => fields.named.len(),
                Fields::Unnamed(fields) => fields.unnamed.len(),
                Fields::Unit => 0,
            })
            .sum();
        self.types.push(TypeFact {
            type_name: item.ident.to_string(),
            qualified_name: self
                .lexical
                .declaration_name(&module_key, &item.ident.to_string()),
            module_key,
            path: self.path.clone(),
            line,
            kind: "enum".to_string(),
            shape: "enum".to_string(),
            field_count: variant_field_count,
            variant_count: item.variants.len(),
            variant_field_count,
            declaration_span: span_line_span(item.span()),
        });
    }

    fn record_fn(&mut self, item: &ItemFn) {
        self.function_count += 1;
        if item.sig.unsafety.is_some() {
            self.bump_escape("unsafe_fn", item.sig.fn_token.span);
            if is_public(&item.vis) {
                self.record_safety_contract(&item.attrs, item.sig.fn_token.span, "unsafe-function");
            }
        }
        if returns_container_ref(&item.sig.output) {
            self.bump_escape("container_ref_return", item.sig.output.span());
        }
        self.maybe_record_test(item);
        let name = item.sig.ident.to_string();
        self.record_function_metrics(
            name.clone(),
            format!("{}::{name}", self.current_module_key()),
            &item.sig,
            &item.block,
        );
    }

    fn record_foreign_mod(&mut self, item: &ItemForeignMod) {
        self.bump_escape("extern_block", item.abi.extern_token.span);
        for child in &item.items {
            if let ForeignItem::Fn(func) = child {
                self.bump_escape("extern_fn", func.sig.fn_token.span);
            }
        }
    }

    fn record_impl(&mut self, item: &ItemImpl) {
        self.record_unsafe_impl(item);
        self.record_deref_impl(item);
        let methods = item.items.iter().filter_map(|child| match child {
            ImplItem::Fn(method) => Some(method),
            _ => None,
        });
        let owner = impl_type_path(&item.self_ty).unwrap_or_else(|| "unknown".to_string());
        let mut method_count = 0;
        for method in methods {
            method_count += 1;
            if method.sig.unsafety.is_some() {
                self.bump_escape("unsafe_fn", method.sig.fn_token.span);
                if item.trait_.is_none() && is_public(&method.vis) {
                    self.record_safety_contract(
                        &method.attrs,
                        method.sig.fn_token.span,
                        "unsafe-method",
                    );
                }
            }
            self.record_method_metrics(&owner, method);
        }
        self.record_impl_fact(item, method_count);
    }

    fn record_unsafe_impl(&mut self, item: &ItemImpl) {
        if item.unsafety.is_none() {
            return;
        }
        self.bump_escape("unsafe_impl", item.impl_token.span);
        if !self.has_safety_rationale(
            item.unsafety
                .as_ref()
                .map_or(item.impl_token.span, |token| token.span),
        ) {
            self.record_finding(
                "rust.safety.undocumented-unsafe",
                "unsafe-impl",
                item.impl_token.span,
                "unsafe impl has no nearby SAFETY rationale",
            );
        }
    }

    fn record_deref_impl(&mut self, item: &ItemImpl) {
        let Some((_, trait_path, _)) = &item.trait_ else {
            return;
        };
        if path_ends_with(trait_path, "Deref") {
            self.bump_escape("deref_impl", trait_path.span());
        }
        if path_ends_with(trait_path, "DerefMut") {
            self.bump_escape("deref_mut_impl", trait_path.span());
        }
    }

    fn record_impl_fact(&mut self, item: &ItemImpl, method_count: usize) {
        let Some(qualified_type_name) = self.impl_owner(&item.self_ty) else {
            // Unsupported ownership does not invalidate parsed bodies, tests or
            // source metrics. Type consumers retain their separate limitation.
            self.type_identity_limitations.push(format!(
                "{}:{}: impl target requires semantic type resolution (unresolved lexical scope or unsupported target)",
                self.path,
                span_start_line(item.impl_token.span)
            ));
            return;
        };
        let type_name = qualified_type_name
            .rsplit("::")
            .next()
            .unwrap_or(&qualified_type_name)
            .to_string();
        self.impls.push(ImplFact {
            type_name,
            qualified_type_name,
            module_key: self.current_module_key(),
            path: self.path.clone(),
            line: span_start_line(item.impl_token.span),
            method_count,
        });
    }

    fn impl_owner(&self, ty: &Type) -> Option<String> {
        let Type::Path(path) = ty else { return None };
        if path.qself.is_some() || path.path.leading_colon.is_some() {
            return None;
        }
        let raw = path_to_string(&path.path);
        if path.path.segments.len() != 1 {
            return (self.block_depth == 0
                || ["crate::", "self::", "super::"]
                    .iter()
                    .any(|prefix| raw.starts_with(prefix)))
            .then_some(raw);
        }
        if let Some(owner) = self.lexical.owner(&raw) {
            return Some(format!("crate::{owner}"));
        }
        if self.block_depth == 0 && !self.lexical.blocked(&raw) {
            return Some(raw);
        }
        // Keep an unresolved observation so type joins count and abstain on it.
        Some(format!("@unresolved_lexical::{raw}"))
    }

    fn record_method_metrics(&mut self, owner: &str, method: &ImplItemFn) {
        for attr in &method.attrs {
            self.note_type_attribute(attr);
        }
        let name = method.sig.ident.to_string();
        self.record_function_metrics(
            name.clone(),
            format!("{}::{owner}::{name}", self.current_module_key()),
            &method.sig,
            &method.block,
        );
    }

    fn note_unexpanded_macro(&mut self, mac: &syn::Macro, kind: &str) {
        let start = mac
            .path
            .segments
            .last()
            .map_or(mac.path.span(), |part| part.ident.span())
            .start();
        let column_utf16 = self
            .source_lines
            .get(start.line.saturating_sub(1))
            .map_or(start.column, |line| {
                line.chars().take(start.column).map(char::len_utf16).sum()
            });
        self.macro_invocations.push(MacroInvocation {
            kind: kind.to_string(),
            macro_path: path_to_string(&mac.path),
            module_key: self.current_module_key(),
            line: start.line,
            column_utf16,
        });
        self.unsupported_patterns.push(format!(
            "{}:{}: unexpanded {kind} macro {}!; generated items/methods are not inventoried",
            self.path,
            span_start_line(mac.path.span()),
            path_to_string(&mac.path)
        ));
    }

    fn record_item_macro(&mut self, item: &syn::ItemMacro) {
        let path = path_to_string(&item.mac.path);
        if path != "macro_rules" {
            self.note_unexpanded_macro(&item.mac, "item");
        }
        self.add_dependency_at(
            path.clone(),
            item.mac
                .path
                .segments
                .last()
                .map_or_else(|| item.mac.path.span(), |segment| segment.ident.span()),
        );
        let tokens = item.mac.tokens.to_string();
        if path == "include" || tokens.contains("mod ") || tokens.contains("mod\n") {
            self.unsupported_patterns.push(format!(
                "{}:{}: possible macro-generated module wiring via {}!",
                self.path,
                span_start_line(item.mac.path.span()),
                path
            ));
        }
        if is_test_generating_macro(&path)
            || tokens.contains("# [ test ]")
            || tokens.contains("#[test]")
        {
            self.unsupported_patterns.push(format!(
                "{}:{}: possible macro-generated tests via {}!",
                self.path,
                span_start_line(item.mac.path.span()),
                path
            ));
        }
        if path.rsplit("::").next() == Some("cfg_select") {
            self.unsupported_patterns.push(format!(
                "{}:{}: cfg_select! conditional items require macro expansion",
                self.path,
                span_start_line(item.mac.path.span())
            ));
        }
    }

    fn record_mod(&mut self, item: &syn::ItemMod) {
        let module_key = child_module_key(&self.current_module_key(), &item.ident.to_string());
        self.child_modules.push(module_key.clone());
        if item.content.is_none()
            && let Some(path) = module_file_path(
                &self.path,
                &self.module_stack,
                self.is_cargo_crate_root,
                &item.ident.to_string(),
                &item.attrs,
            )
        {
            self.module_files.push(ModuleFileFact {
                module_key,
                path,
                line: span_start_line(item.mod_token.span),
                documentation_scope_unknown: self.documentation_scope_unknown
                    || self.documentation_unknown_depth > 0
                    || rust_quality_lens_helpers::documentation::scope_unknown(&item.attrs),
                documentation_test_scope: self.documentation_test_scope
                    || self.documentation_test_depth > 0
                    || rust_quality_lens_helpers::documentation::test_only(&item.attrs),
                documentation_hidden: self.documentation_hidden
                    || self.documentation_hidden_depth > 0
                    || Docs::from_attrs(&item.attrs).hidden,
                test_code: has_test_attrs(&item.attrs)
                    || self
                        .module_stack
                        .iter()
                        .any(|module| matches!(module.as_str(), "test" | "tests")),
            });
        }
        if item.ident == "tests" {
            self.has_inline_tests = true;
        }
    }

    fn record_static(&mut self, item: &ItemStatic) {
        if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
            self.bump_escape("static_mut", item.static_token.span);
        }
    }

    fn record_struct(&mut self, item: &ItemStruct) {
        let (shape, field_count) = match &item.fields {
            Fields::Named(fields) => ("named", fields.named.len()),
            Fields::Unnamed(fields) => ("tuple", fields.unnamed.len()),
            Fields::Unit => ("unit", 0),
        };
        let line = span_start_line(item.struct_token.span);
        let module_key = self.current_module_key();
        self.types.push(TypeFact {
            type_name: item.ident.to_string(),
            qualified_name: self
                .lexical
                .declaration_name(&module_key, &item.ident.to_string()),
            module_key,
            path: self.path.clone(),
            line,
            kind: "struct".to_string(),
            shape: shape.to_string(),
            field_count,
            variant_count: 0,
            variant_field_count: 0,
            declaration_span: span_line_span(item.span()),
        });
    }

    fn record_use(&mut self, item: &ItemUse) {
        collect_use_tree(
            ("", None),
            &item.tree,
            &mut self.dependencies,
            &mut self.dependency_references,
            &mut self.escape_counts,
            &mut self.escape_locations,
        );
    }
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

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print_usage();
        return Ok(());
    }
    if args.len() != 2 {
        print_usage();
        return Err("expected exactly one paths file argument".into());
    }

    let paths = read_paths_file(&args[1])?;
    let crate_roots = cargo_crate_roots()?;
    let mut results = Vec::new();

    for path in &paths {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) => {
                results.push(failed_record(path, format!("read_error: {error}")));
                continue;
            }
        };
        let file = match syn::parse_file(&content) {
            Ok(file) => file,
            Err(error) => {
                results.push(tree_sitter_fallback(path, &content, &error.to_string()));
                continue;
            }
        };
        let mut visitor = FactVisitor::new(path, &content);
        visitor.is_cargo_crate_root = crate_roots.contains(
            &Path::new(path)
                .canonicalize()
                .unwrap_or_else(|_| path.into()),
        );
        visitor.visit_file(&file);
        results.push(visitor.into_facts());
    }

    println!("{}", serde_json::to_string_pretty(&results)?);
    Ok(())
}

fn tree_sitter_fallback(path: &str, content: &str, syn_error: &str) -> FileFacts {
    let mut facts =
        FactVisitor::new(path, content).into_facts_with_status(format!("parse_error: {syn_error}"));
    let mut parser = tree_sitter::Parser::new();
    let language = tree_sitter_rust::LANGUAGE.into();
    if let Err(error) = parser.set_language(&language) {
        facts
            .unsupported_patterns
            .push(format!("tree-sitter-rust initialization failed: {error}"));
        return facts;
    }
    let Some(tree) = parser.parse(content, None) else {
        facts
            .unsupported_patterns
            .push("tree-sitter-rust did not return a syntax tree".to_string());
        return facts;
    };

    let root = tree.root_node();
    facts.syntax_backend = "tree-sitter-rust".to_string();
    facts.syntax_error_count = tree_sitter_error_count(root);
    facts.functions = tree_sitter_functions(root, content, path);
    facts.function_count = facts.functions.len();
    facts.parse_status = format!(
        "parse_error: {syn_error}; tree_sitter_recovered=true; tree_sitter_error_nodes={}",
        facts.syntax_error_count
    );
    facts
}

fn tree_sitter_error_count(node: tree_sitter::Node<'_>) -> usize {
    let mut count = usize::from(node.is_error() || node.is_missing());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        count += tree_sitter_error_count(child);
    }
    count
}

fn tree_sitter_functions(
    node: tree_sitter::Node<'_>,
    source: &str,
    path: &str,
) -> Vec<FunctionFact> {
    let mut functions = Vec::new();
    collect_tree_sitter_functions(node, source.as_bytes(), path, &mut functions);
    functions
}

fn collect_tree_sitter_functions(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    path: &str,
    functions: &mut Vec<FunctionFact>,
) {
    if node.kind() == "function_item"
        && let (Some(name_node), Some(body)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("body"),
        )
        && let Ok(name) = name_node.utf8_text(source)
    {
        let (module_key, owner) = tree_sitter_function_context(node, source, path);
        let qualified_name = owner.map_or_else(
            || format!("{module_key}::{name}"),
            |owner| format!("{module_key}::{owner}::{name}"),
        );
        let mut complexity = TreeSitterComplexity {
            cyclomatic_complexity: 1,
            ..TreeSitterComplexity::default()
        };
        tree_sitter_complexity(body, 0, &mut complexity);
        let start_line = node.start_position().row + 1;
        let end_line = body.end_position().row + 1;
        functions.push(FunctionFact {
            name: name.to_string(),
            qualified_name,
            module_key,
            path: normalize_path(path),
            start_line,
            end_line,
            source_line_count: end_line.saturating_sub(start_line) + 1,
            branch_pressure: 0,
            path_pressure: 0,
            max_nesting_depth: 0,
            cyclomatic_complexity: complexity.cyclomatic_complexity,
            cognitive_complexity: complexity.cognitive_complexity,
            halstead: None,
        });
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_tree_sitter_functions(child, source, path, functions);
    }
}

fn tree_sitter_function_context(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    path: &str,
) -> (String, Option<String>) {
    let base = module_key_for_path(path);
    let mut modules = Vec::new();
    let mut owner = None;
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        match parent.kind() {
            "mod_item" => modules.extend(tree_sitter_field_text(parent, "name", source)),
            "impl_item" if owner.is_none() => {
                owner = tree_sitter_field_text(parent, "type", source)
                    .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            _ => {}
        }
        ancestor = parent.parent();
    }
    modules.reverse();
    (tree_sitter_module_key(base, modules), owner)
}

fn tree_sitter_field_text(
    node: tree_sitter::Node<'_>,
    field: &str,
    source: &[u8],
) -> Option<String> {
    node.child_by_field_name(field)?
        .utf8_text(source)
        .ok()
        .map(str::to_string)
}

fn tree_sitter_module_key(base: String, modules: Vec<String>) -> String {
    if modules.is_empty() {
        return base;
    }
    let prefix = (!matches!(base.as_str(), "lib" | "main")).then_some(base);
    prefix
        .into_iter()
        .chain(modules)
        .collect::<Vec<_>>()
        .join("::")
}

#[derive(Default)]
struct TreeSitterComplexity {
    cyclomatic_complexity: usize,
    cognitive_complexity: usize,
}

fn tree_sitter_complexity(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) {
    let child_nesting = update_tree_sitter_complexity(node, nesting, metrics);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        tree_sitter_complexity(child, child_nesting, metrics);
    }
}

fn update_tree_sitter_complexity(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    match node.kind() {
        "if_expression" => update_tree_sitter_if(node, nesting, metrics),
        "for_expression" | "while_expression" | "loop_expression" => {
            update_tree_sitter_structure(nesting, true, metrics)
        }
        "match_expression" => update_tree_sitter_structure(nesting, false, metrics),
        "match_arm" | "try_expression" => {
            metrics.cyclomatic_complexity += 1;
            nesting
        }
        "match_pattern" if node.child_by_field_name("condition").is_some() => {
            metrics.cyclomatic_complexity += 1;
            metrics.cognitive_complexity += 1;
            nesting
        }
        "let_chain" => {
            let decision_count = node.named_child_count().saturating_sub(1);
            metrics.cyclomatic_complexity += decision_count;
            metrics.cognitive_complexity += usize::from(decision_count > 0);
            nesting
        }
        "else_clause" => {
            metrics.cognitive_complexity += 1;
            nesting
        }
        "closure_expression" => nesting + 1,
        "binary_expression" => {
            update_tree_sitter_binary(node, metrics);
            nesting
        }
        "break_expression" | "continue_expression" => {
            metrics.cognitive_complexity += usize::from(tree_sitter_has_label(node));
            nesting
        }
        _ => nesting,
    }
}

fn update_tree_sitter_if(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    metrics.cyclomatic_complexity += 1;
    if node
        .parent()
        .is_some_and(|parent| parent.kind() == "else_clause")
    {
        return nesting;
    }
    metrics.cognitive_complexity += 1 + nesting;
    nesting + 1
}

fn update_tree_sitter_structure(
    nesting: usize,
    cyclomatic_increment: bool,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    metrics.cyclomatic_complexity += usize::from(cyclomatic_increment);
    metrics.cognitive_complexity += 1 + nesting;
    nesting + 1
}

fn update_tree_sitter_binary(node: tree_sitter::Node<'_>, metrics: &mut TreeSitterComplexity) {
    if tree_sitter_logical_operator(node).is_none() {
        return;
    }
    metrics.cyclomatic_complexity += 1;
    let parent_is_logical = node
        .parent()
        .is_some_and(|parent| tree_sitter_logical_operator(parent).is_some());
    if !parent_is_logical {
        metrics.cognitive_complexity += tree_sitter_logical_sequence(node);
    }
}

fn tree_sitter_has_label(node: tree_sitter::Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| child.kind() == "label")
}

fn tree_sitter_logical_operator(node: tree_sitter::Node<'_>) -> Option<&'static str> {
    if node.kind() != "binary_expression" {
        return None;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find_map(|child| match child.kind() {
            "&&" => Some("&&"),
            "||" => Some("||"),
            _ => None,
        })
}

fn tree_sitter_logical_sequence(node: tree_sitter::Node<'_>) -> usize {
    fn collect(node: tree_sitter::Node<'_>, operators: &mut Vec<&'static str>) {
        if let Some(operator) = tree_sitter_logical_operator(node) {
            let mut cursor = node.walk();
            let children = node.named_children(&mut cursor).collect::<Vec<_>>();
            if let Some(left) = children.first() {
                collect(*left, operators);
            }
            operators.push(operator);
            if let Some(right) = children.last()
                && children.len() > 1
            {
                collect(*right, operators);
            }
        }
    }

    let mut operators = Vec::new();
    collect(node, &mut operators);
    usize::from(!operators.is_empty())
        + operators
            .array_windows::<2>()
            .filter(|pair| pair[0] != pair[1])
            .count()
}

fn failed_record(path: &str, parse_status: String) -> FileFacts {
    let mut facts = FactVisitor::new(path, "").into_facts_with_status(parse_status);
    facts.syntax_backend = "none".to_string();
    facts.source_metrics_available = false;
    facts
}

fn target_kind_for_path(path: &str) -> &'static str {
    let path = normalize_path(path);
    let relative = path.split("/src/").nth(1).map(|rest| format!("src/{rest}"));
    let path = relative.as_deref().unwrap_or(&path);
    let parts = path.split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["src", "lib.rs"] => "lib",
        ["src", "main.rs"] => "bin",
        ["src", "bin", ..] => "bin",
        ["tests", file] if file.ends_with(".rs") => "test",
        ["benches", file] if file.ends_with(".rs") => "bench",
        ["examples", file] if file.ends_with(".rs") => "example",
        _ => "module",
    }
}

fn entrypoint_kind_for_path(path: &str) -> Option<&'static str> {
    match target_kind_for_path(path) {
        "bin" => Some("bin"),
        "test" => Some("test"),
        "bench" => Some("bench"),
        "example" => Some("example"),
        _ => None,
    }
}

fn collect_use_tree(
    prefix: (&str, Option<Span>),
    tree: &UseTree,
    dependencies: &mut Vec<String>,
    dependency_references: &mut Vec<DependencyReferenceFact>,
    escape_counts: &mut BTreeMap<String, usize>,
    escape_locations: &mut Vec<LocationFact>,
) {
    let (prefix, prefix_span) = prefix;
    match tree {
        UseTree::Path(path) => {
            let next = join_path(prefix, &path.ident.to_string());
            dependencies.push(next.clone());
            push_dependency_reference(dependency_references, next.clone(), path.ident.span());
            collect_use_tree(
                (&next, Some(path.ident.span())),
                &path.tree,
                dependencies,
                dependency_references,
                escape_counts,
                escape_locations,
            );
        }
        UseTree::Name(name) => {
            let path = join_path(prefix, &name.ident.to_string());
            dependencies.push(path.clone());
            push_dependency_reference(dependency_references, path, name.ident.span());
        }
        UseTree::Rename(rename) => {
            let path = join_path(prefix, &rename.ident.to_string());
            dependencies.push(path.clone());
            push_dependency_reference(dependency_references, path, rename.ident.span());
        }
        UseTree::Glob(glob) => {
            dependencies.push(format!("{prefix}::*"));
            push_dependency_reference(
                dependency_references,
                format!("{prefix}::*"),
                prefix_span.unwrap_or(glob.star_token.span),
            );
            *escape_counts.entry("glob_import".to_string()).or_insert(0) += 1;
            escape_locations.push(LocationFact {
                kind: "glob_import".to_string(),
                line: span_start_line(glob.star_token.span),
            });
        }
        UseTree::Group(group) => {
            for child in &group.items {
                collect_use_tree(
                    (prefix, prefix_span),
                    child,
                    dependencies,
                    dependency_references,
                    escape_counts,
                    escape_locations,
                );
            }
        }
    }
}

fn push_dependency_reference(
    references: &mut Vec<DependencyReferenceFact>,
    raw_path: String,
    span: Span,
) {
    let start = span.start();
    references.push(DependencyReferenceFact {
        raw_path,
        line: start.line,
        column: start.column,
    });
}

fn join_path(prefix: &str, next: &str) -> String {
    if prefix.is_empty() {
        next.to_string()
    } else {
        format!("{prefix}::{next}")
    }
}

fn child_module_key(parent: &str, child: &str) -> String {
    if parent == "lib" || parent == "main" || parent.is_empty() {
        child.to_string()
    } else {
        format!("{parent}::{child}")
    }
}

fn module_file_path(
    current_path: &str,
    inline_modules: &[String],
    is_crate_root: bool,
    child_name: &str,
    attrs: &[Attribute],
) -> Option<String> {
    let current = Path::new(current_path);
    let current_dir = current.parent().unwrap_or_else(|| Path::new(""));
    let mut child_dir = if is_crate_root
        || current
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "lib.rs" || name == "main.rs" || name == "mod.rs")
    {
        current_dir.to_path_buf()
    } else {
        current_dir.join(current.file_stem().unwrap_or_default())
    };
    for module in inline_modules {
        child_dir.push(module);
    }
    if let Some(attr_path) = path_attr_value(attrs) {
        let directory = if inline_modules.is_empty() {
            current_dir
        } else {
            &child_dir
        };
        return Some(normalize_path(&directory.join(attr_path).to_string_lossy()));
    }
    let candidates = [
        child_dir.join(format!("{child_name}.rs")),
        child_dir.join(child_name).join("mod.rs"),
    ];
    candidates
        .iter()
        .find(|candidate| candidate.exists())
        .map(|candidate| normalize_path(&candidate.to_string_lossy()))
}

fn path_attr_value(attrs: &[Attribute]) -> Option<String> {
    for attr in attrs {
        if path_to_string(attr.path()) != "path" {
            continue;
        }
        if let syn::Meta::NameValue(name_value) = &attr.meta
            && let syn::Expr::Lit(expr_lit) = &name_value.value
            && let syn::Lit::Str(lit) = &expr_lit.lit
        {
            return Some(lit.value());
        }
    }
    None
}

fn impl_type_path(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => Some(path_to_string(&path.path)),
        Type::Reference(reference) => impl_type_path(&reference.elem),
        _ => None,
    }
}

fn type_dependency_string(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => Some(path_to_string(&path.path)),
        Type::Reference(reference) => type_dependency_string(&reference.elem),
        Type::Ptr(pointer) => type_dependency_string(&pointer.elem),
        Type::Slice(slice) => type_dependency_string(&slice.elem),
        Type::Array(array) => type_dependency_string(&array.elem),
        Type::Paren(paren) => type_dependency_string(&paren.elem),
        Type::Group(group) => type_dependency_string(&group.elem),
        _ => None,
    }
}

fn returns_container_ref(output: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Reference(reference) = ty.as_ref() else {
        return false;
    };
    if reference.mutability.is_some() {
        return false;
    }
    let Type::Path(path) = reference.elem.as_ref() else {
        return false;
    };
    path.path
        .segments
        .last()
        .map(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "Vec"
                    | "HashMap"
                    | "BTreeMap"
                    | "HashSet"
                    | "BTreeSet"
                    | "Option"
                    | "Box"
                    | "Rc"
                    | "Arc"
                    | "String"
            )
        })
        .unwrap_or(false)
}

fn is_public(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
}

fn has_test_attrs(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let path = path_to_string(attr.path());
        is_test_attribute(&path)
            || (path == "cfg" && attr.meta.to_token_stream().to_string().contains("test"))
    })
}

fn is_test_attribute(path: &str) -> bool {
    let tail = path.rsplit("::").next().unwrap_or(path);
    matches!(
        tail,
        "test" | "rstest" | "test_case" | "wasm_bindgen_test" | "quickcheck"
    ) || path.ends_with("::test")
        || path.ends_with("::rstest")
        || path.ends_with("::test_case")
}

fn is_test_generating_macro(path: &str) -> bool {
    let tail = path.rsplit("::").next().unwrap_or(path);
    matches!(
        tail,
        "proptest" | "quickcheck" | "parameterized" | "rstest_reuse" | "test_suite" | "test_matrix"
    )
}

fn is_linkage_attribute(path: &str, tokens: &str) -> bool {
    matches!(
        path,
        "no_mangle" | "export_name" | "link_name" | "link_section" | "used"
    ) || (path == "unsafe"
        && ["no_mangle", "export_name", "link_name", "link_section"]
            .iter()
            .any(|name| tokens.contains(name)))
}

fn is_raw_memory_api(name: &str) -> bool {
    matches!(
        name,
        "assume_init"
            | "assume_init_drop"
            | "assume_init_mut"
            | "assume_init_read"
            | "assume_init_ref"
            | "as_mut_unchecked"
            | "as_ref_unchecked"
            | "dangling_ptr"
            | "expose_provenance"
            | "unchecked_neg"
            | "unchecked_shl"
            | "unchecked_shr"
            | "with_exposed_provenance"
            | "with_exposed_provenance_mut"
            | "without_provenance"
    )
}

fn path_to_string(path: &syn::Path) -> String {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

fn path_ends_with(path: &syn::Path, tail: &str) -> bool {
    path.segments
        .last()
        .map(|segment| segment.ident == tail)
        .unwrap_or(false)
}

fn span_start_line(span: Span) -> usize {
    span.start().line
}

fn span_line_span(span: Span) -> usize {
    let start = span.start().line;
    let end = span.end().line;
    end.saturating_sub(start) + 1
}

fn print_usage() {
    eprintln!("Usage: rust_facts <paths_file>");
}

#[cfg(test)]
mod tests {
    use super::FactVisitor;
    use syn::visit::Visit;

    #[test]
    fn halstead_scopes_include_nested_code_without_double_counting_the_file() {
        let extracted =
            facts("fn outer() { let closure = |x| x + 1; fn inner() { 42; } closure(1); }");
        let outer = extracted
            .functions
            .iter()
            .find(|function| function.name == "outer");
        let inner = extracted
            .functions
            .iter()
            .find(|function| function.name == "inner");
        let (Some(file), Some(outer), Some(inner)) = (
            extracted.halstead.as_ref(),
            outer.and_then(|function| function.halstead.as_ref()),
            inner.and_then(|function| function.halstead.as_ref()),
        ) else {
            panic!("Halstead scopes should be measured")
        };
        assert_eq!(file.total_operators, outer.total_operators);
        assert_eq!(file.total_operands, outer.total_operands);
        assert!(inner.total_operators.get() > 0);
        assert!(inner.total_operands < outer.total_operands);

        let extracted = facts("struct S; impl S { pub fn method(&self) -> bool { true } }");
        let Some(method) = extracted
            .functions
            .iter()
            .find(|function| function.name == "method")
        else {
            panic!("method should be inventoried")
        };
        let Some(metrics) = method.halstead.as_ref() else {
            panic!("method should be measured")
        };
        // fn, (), &, ->, {}; method, self, bool, true. Visibility is excluded.
        assert_eq!(metrics.total_operators.get(), 5);
        assert_eq!(metrics.total_operands.get(), 4);
    }

    fn facts(source: &str) -> super::FileFacts {
        let Ok(file) = syn::parse_file(source) else {
            panic!("test source should parse");
        };
        let mut visitor = FactVisitor::new("src/lib.rs", source);
        visitor.visit_file(&file);
        visitor.into_facts()
    }

    #[test]
    fn macro_sites_keep_context_and_utf16_invocation_positions() {
        let conditional = facts("cfg_select! { unix => { mod unix; } _ => { mod fallback; } }");
        assert!(
            conditional
                .unsupported_patterns
                .iter()
                .any(|pattern| pattern.contains("cfg_select!"))
        );
        let parsed = facts(
            "macro_rules! make { () => {} }\n/* é😀 */ make!();\nstruct Owner; impl Owner { make!(); }\n",
        );
        assert_eq!(parsed.macro_invocations.len(), 2);
        let item = &parsed.macro_invocations[0];
        assert_eq!(item.kind, "item");
        assert_eq!(item.macro_path, "make");
        assert_eq!(item.line, 2);
        assert_eq!(item.column_utf16, "/* é😀 */ ".encode_utf16().count());
        assert_eq!(parsed.macro_invocations[1].kind, "impl");
    }

    #[test]
    fn local_identifiers_do_not_become_module_dependencies() {
        let facts = facts(
            r#"
mod service;
fn local() {
    let service = 1;
    let _ = service;
    crate::service::run();
}
"#,
        );
        assert!(
            facts
                .dependencies
                .iter()
                .any(|dependency| dependency == "crate::service::run")
        );
        assert!(
            !facts
                .dependencies
                .iter()
                .any(|dependency| dependency == "service")
        );
    }

    #[test]
    fn attributes_are_counted_once_at_every_ast_level() {
        let result = facts(
            r#"
#![allow(clippy::unwrap_used)]
#[allow(dead_code)] struct S { #[allow(unused)] field: u8 }
impl S { #[expect(unused)] fn method(&self) {} }
#[allow(unused)] mod nested { #![allow(unused)] }
"#,
        );
        assert_eq!(result.escape_counts.get("clippy_suppression"), Some(&1));
        assert_eq!(result.escape_counts.get("lint_suppression"), Some(&5));
    }

    #[test]
    fn glob_navigation_points_to_the_module_but_escape_evidence_points_to_the_star() {
        let source = "use self::__interfaces::*;\nuse crate::protocol::{\n    *, nested::{*}\n};\n";
        let facts = facts(source);
        let globs = facts
            .dependency_references
            .iter()
            .filter(|reference| reference.raw_path.ends_with("::*"))
            .collect::<Vec<_>>();
        assert_eq!(globs.len(), 3);
        for (reference, token) in globs.iter().zip(["protocol", "nested", "__interfaces"]) {
            let Some(line) = source.lines().nth(reference.line - 1) else {
                panic!("glob reference must point into the fixture");
            };
            assert!(
                line[reference.column..].starts_with(token),
                "{}",
                reference.raw_path
            );
        }
        let lines = facts
            .escape_locations
            .iter()
            .filter(|location| location.kind == "glob_import")
            .map(|location| location.line)
            .collect::<Vec<_>>();
        assert_eq!(lines, [1, 3, 3]); // every glob retains its own escape evidence
    }

    #[test]
    fn documentation_members_do_not_recalibrate_structural_public_surface() {
        let observed = facts(
            "pub struct Record { pub value: u8 }\nimpl Record { pub fn value(&self) -> u8 { self.value } }\n#[doc(hidden)] pub fn hidden() {}\n",
        );
        assert_eq!(observed.public_api_count, 2);
        assert_eq!(observed.documentation_public_api_count, 3);
    }

    #[test]
    fn public_reexports_contribute_to_api_surface() {
        let undocumented = facts("pub use crate::service::run;");
        assert_eq!(undocumented.public_api_count, 1);
        assert_eq!(undocumented.documented_public_api_count, 0);

        let documented = facts("/// Runs the service.\npub use crate::service::run;");
        assert_eq!(documented.documented_public_api_count, 1);
    }

    #[test]
    fn safety_and_panic_findings_keep_source_evidence() {
        let documented = facts(
            r#"
/// # Safety
/// The pointer must be valid.
pub unsafe fn raw(pointer: *const i32) -> i32 {
    // SAFETY: the caller guarantees pointer validity.
    unsafe { *pointer }
}
"#,
        );
        assert!(documented.quality_findings.is_empty());
        let raw = facts(
            r#"
fn inspect(pointer: *const i32, value: std::mem::MaybeUninit<i32>) {
    let _ = unsafe { pointer.as_ref_unchecked() };
    let _ = unsafe { value.assume_init_ref() };
    let _ = std::ptr::without_provenance::<i32>(1);
}
"#,
        );
        assert_eq!(raw.escape_counts.get("unsafe_api"), Some(&3));
        assert_eq!(
            raw.quality_findings
                .iter()
                .filter(|finding| finding.rule_id == "rust.memory.raw-api")
                .count(),
            3
        );
        let facts = facts(
            r#"
pub unsafe fn raw(pointer: *const i32) -> i32 {
    unsafe { *pointer }
}

fn load(value: Option<i32>) -> i32 {
    value.unwrap()
}
"#,
        );
        assert!(facts.quality_findings.iter().any(|finding| {
            finding.rule_id == "rust.safety.missing-safety-docs" && finding.line == 2
        }));
        assert!(facts.quality_findings.iter().any(|finding| {
            finding.rule_id == "rust.safety.undocumented-unsafe" && finding.line == 3
        }));
        assert!(
            facts
                .quality_findings
                .iter()
                .any(|finding| finding.rule_id == "rust.reliability.unwrap")
        );
    }

    #[test]
    fn reliability_findings_identify_test_scopes() {
        let facts = facts(
            r#"
#[cfg(test)]
mod checks {
    fn helper(value: Option<i32>) -> i32 { value.unwrap() }
}

#[test]
fn direct_test() { panic!("expected test panic"); }
"#,
        );
        let test_scoped = facts
            .quality_findings
            .iter()
            .filter(|finding| finding.test_code)
            .count();
        assert_eq!(test_scoped, 2);
        assert_eq!(test_scoped, facts.quality_findings.len());
        let facts = self::facts(
            r#"
#[test]
#[ignore]
fn checks_value() {
    let value = crate::calculate();
    assert_eq!(value, 42);
    assert!(crate::is_valid());
    test_support::assert_kind(value);
}
"#,
        );
        let Some(test) = facts.tests.first() else {
            panic!("test fact should exist");
        };
        assert_eq!(test.assertion_count, 3);
        assert_eq!(test.sut_call_count, 3);
        assert!(test.ignored);
        let facts = self::facts(
            r#"
#[cfg(test)]
#[path = "test_support.rs"]
mod test_support;
"#,
        );
        assert_eq!(facts.module_files.len(), 1);
        assert!(facts.module_files[0].test_code);
    }

    #[test]
    fn syntax_failures_preserve_text_source_metrics() {
        let source = "//! Partial file\nfn broken( {\n    // retained comment\n";
        let facts = FactVisitor::new("src/broken.rs", source)
            .into_facts_with_status("parse_error: expected pattern".to_string());

        assert!(facts.source_metrics_available);
        assert_eq!(facts.syntax_backend, "text");
        assert!(facts.parse_status.starts_with("parse_error:"));
        assert_eq!(facts.source_line_count, 3);
        assert_eq!(facts.source_nonblank_line_count, 1);
        assert_eq!(facts.source_comment_line_count, 2);
        assert!(!facts.has_crate_docs);
        assert!(facts.crate_documentation_unknown);
        assert!(!facts.documentation_limitations.is_empty());
        assert!(facts.functions.is_empty());
    }

    #[test]
    fn tree_sitter_recovers_functions_from_a_partially_invalid_file() {
        let source = r#"
fn recovered(left: bool, right: bool) -> bool {
    if left && right { true } else { false }
}

fn broken( {
"#;
        let facts = super::tree_sitter_fallback("src/lib.rs", source, "expected pattern");

        assert_eq!(facts.syntax_backend, "tree-sitter-rust");
        assert!(facts.syntax_error_count > 0);
        assert!(facts.parse_status.contains("tree_sitter_recovered=true"));
        let Some(function) = facts
            .functions
            .iter()
            .find(|function| function.name == "recovered")
        else {
            panic!("valid function should be recovered");
        };
        assert_eq!(function.cyclomatic_complexity, 3);
        assert_eq!(function.cognitive_complexity, 3);
    }

    #[test]
    fn tree_sitter_standard_metrics_match_syn_on_valid_rust() {
        for (name, cognitive, source) in [
            (
                "nested",
                7,
                r#"
fn nested(left: bool, right: bool) {
    if left && right {
        while left {
            if right { break; }
        }
    }
}
"#,
            ),
            (
                "guarded",
                3,
                r#"
fn guarded(input: Option<i32>, limit: Result<i32, ()>) -> i32 {
    match input {
        Some(value) if let Ok(max) = limit && value < max => value,
        _ => 0,
    }
}
"#,
            ),
        ] {
            let syn_facts = facts(source);
            let tree_sitter_facts =
                super::tree_sitter_fallback("src/lib.rs", source, "forced fallback");
            let Some(syn_function) = syn_facts.functions.first() else {
                panic!("syn function should exist");
            };
            let Some(tree_sitter_function) = tree_sitter_facts.functions.first() else {
                panic!("tree-sitter function should exist");
            };

            assert_eq!(syn_function.name, name);
            assert_eq!(syn_function.cyclomatic_complexity, 5, "{name}");
            assert_eq!(syn_function.cognitive_complexity, cognitive, "{name}");
            if name == "nested" {
                assert_eq!(tree_sitter_facts.syntax_error_count, 0);
                assert_eq!(syn_function.max_nesting_depth, 3);
                assert!(syn_function.branch_pressure >= 6);
                assert!(syn_function.path_pressure >= 4);
            }
            assert_eq!(
                tree_sitter_function.cyclomatic_complexity,
                syn_function.cyclomatic_complexity
            );
            assert_eq!(
                tree_sitter_function.cognitive_complexity,
                syn_function.cognitive_complexity
            );
        }
    }
}
