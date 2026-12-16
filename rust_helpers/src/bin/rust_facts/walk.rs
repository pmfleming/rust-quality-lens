//! The syntax walk that drives fact collection.
use super::syntax::{
    declares_types, has_test_attrs, is_public, is_raw_memory_api, item_attributes, path_ends_with,
    path_to_string, test_only_attrs, type_dependency_string,
};
use super::{FactVisitor, LineSpan};
use rust_quality_lens_helpers::{
    documentation::{Docs, Inventory, item_metadata},
    halstead,
};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, ExprCall, ExprPath, ExprRawAddr, ImplItemFn, Item, ItemFn, TypePath};

impl<'ast> Visit<'ast> for FactVisitor {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.scan_attr(attr);
        visit::visit_attribute(self, attr);
    }

    fn visit_file(&mut self, file: &'ast syn::File) {
        self.local_macros = rust_quality_lens_helpers::expansion::local_macro_names(file);
        self.record_imports(file);
        self.test_only_file = test_only_attrs(&file.attrs);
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
        let test_only = test_only_attrs(item_attributes(i));
        if test_only {
            self.enter_test_only(i.span());
        }
        self.visit_item_kind(i);
        self.test_only_depth -= usize::from(test_only);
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
    /// Records `span` as test-only unless a test-only item encloses it.
    pub(super) fn enter_test_only(&mut self, span: proc_macro2::Span) {
        if self.test_only_depth == 0 {
            self.test_only_spans.push(LineSpan {
                start_line: span.start().line,
                end_line: span.end().line,
            });
        }
        self.test_only_depth += 1;
    }

    fn visit_item_kind(&mut self, i: &Item) {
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

    pub(super) fn visit_function_item(&mut self, item: &Item, function: &ItemFn) {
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
        let neutral = !declares_types(&function.block);
        self.type_neutral_depth += usize::from(neutral);
        visit::visit_item(self, item);
        self.type_neutral_depth -= usize::from(neutral);
        self.test_scope_depth = self
            .test_scope_depth
            .saturating_sub(usize::from(test_scope));
        self.lexical.leave();
    }

    pub(super) fn visit_module_item(&mut self, item: &Item, module: &syn::ItemMod) {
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

    // Preserve the v4 risk/clone model's item-only, visibility-based input,
    // which never counted trait aliases. Documentation v2 has a different
    // denominator and must not recalibrate it.
    fn record_structural_public_api(&mut self, item: &Item) {
        if !matches!(item, Item::TraitAlias(_)) && item_metadata(item).1.is_some_and(is_public) {
            self.public_api_count += 1;
        }
    }
}
