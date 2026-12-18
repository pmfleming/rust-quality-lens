//! Facts recorded per item: types, impls, traits, functions, modules, macros,
//! statics and imports.
use super::syntax::{
    child_module_key, collect_use_tree, has_test_attrs, impl_type_path, is_public,
    is_test_generating_macro, module_file_path, path_ends_with, path_to_string,
    returns_container_ref, span_line_span, span_start_line, test_only_attrs, utf16_column,
};
use super::{FactVisitor, ImplFact, MacroInvocation, ModuleFileFact, TypeFact};
use proc_macro2::Span;
use rust_quality_lens_helpers::documentation::Docs;
use syn::spanned::Spanned;
use syn::{
    Attribute, Fields, ForeignItem, Ident, ImplItem, ImplItemFn, ItemEnum, ItemFn, ItemForeignMod,
    ItemImpl, ItemStatic, ItemStruct, ItemUse, Type,
};

impl FactVisitor {
    pub(super) fn record_safety_contract(&mut self, attrs: &[Attribute], span: Span, kind: &str) {
        let docs = Docs::from_attrs(attrs);
        if docs.unknown {
            self.safety_limitations.push(format!(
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

    pub(super) fn record_trait(&mut self, item: &syn::ItemTrait) {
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

    pub(super) fn record_enum(&mut self, item: &ItemEnum) {
        let variant_field_count = item
            .variants
            .iter()
            .map(|variant| match &variant.fields {
                Fields::Named(fields) => fields.named.len(),
                Fields::Unnamed(fields) => fields.unnamed.len(),
                Fields::Unit => 0,
            })
            .sum();
        let fact = TypeFact {
            field_count: variant_field_count,
            variant_count: item.variants.len(),
            variant_field_count,
            ..self.type_fact(&item.ident, item.enum_token.span, item.span(), "enum")
        };
        self.types.push(fact);
    }

    /// A type declared as `name` by the `kind` keyword at `keyword`, with no
    /// fields or variants counted yet; its shape is its kind.
    fn type_fact(&self, name: &Ident, keyword: Span, item: Span, kind: &str) -> TypeFact {
        let module_key = self.current_module_key();
        TypeFact {
            type_name: name.to_string(),
            qualified_name: self
                .lexical
                .declaration_name(&module_key, &name.to_string()),
            module_key,
            path: self.path.clone(),
            line: span_start_line(keyword),
            kind: kind.to_string(),
            shape: kind.to_string(),
            field_count: 0,
            variant_count: 0,
            variant_field_count: 0,
            declaration_span: span_line_span(item),
        }
    }

    pub(super) fn record_fn(&mut self, item: &ItemFn) {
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

    pub(super) fn record_foreign_mod(&mut self, item: &ItemForeignMod) {
        self.bump_escape("extern_block", item.abi.extern_token.span);
        for child in &item.items {
            if let ForeignItem::Fn(func) = child {
                self.bump_escape("extern_fn", func.sig.fn_token.span);
            }
        }
    }

    pub(super) fn record_impl(&mut self, item: &ItemImpl) {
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
            self.record_method(item, &owner, method);
        }
        self.record_impl_fact(item, method_count);
    }

    fn record_method(&mut self, item: &ItemImpl, owner: &str, method: &ImplItemFn) {
        if test_only_attrs(&method.attrs) {
            self.enter_test_only(method.span());
            self.test_only_depth -= 1;
        }
        if method.sig.unsafety.is_some() {
            self.bump_escape("unsafe_fn", method.sig.fn_token.span);
            if item.trait_.is_none() && is_public(&method.vis) {
                let span = method.sig.fn_token.span;
                self.record_safety_contract(&method.attrs, span, "unsafe-method");
            }
        }
        self.record_method_metrics(owner, method);
    }

    pub(super) fn record_unsafe_impl(&mut self, item: &ItemImpl) {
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

    pub(super) fn record_deref_impl(&mut self, item: &ItemImpl) {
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

    pub(super) fn record_impl_fact(&mut self, item: &ItemImpl, method_count: usize) {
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
            method_count,
        });
    }

    pub(super) fn impl_owner(&self, ty: &Type) -> Option<String> {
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

    pub(super) fn record_method_metrics(&mut self, owner: &str, method: &ImplItemFn) {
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

    pub(super) fn note_unexpanded_macro(&mut self, mac: &syn::Macro, kind: &str) {
        let start = mac
            .path
            .segments
            .last()
            .map_or(mac.path.span(), |part| part.ident.span())
            .start();
        let column_utf16 = utf16_column(&self.source_lines, start.line, start.column);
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

    pub(super) fn record_item_macro(&mut self, item: &syn::ItemMacro) {
        let path = path_to_string(&item.mac.path);
        let known =
            rust_quality_lens_helpers::expansion::trusted_item_macro(&path, &self.local_macros);
        if path != "macro_rules" && !known {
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

    pub(super) fn record_mod(&mut self, item: &syn::ItemMod) {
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
            let fact = self.module_file_fact(item, module_key, path);
            self.module_files.push(fact);
        }
    }

    /// A declaration of `item`, mounting `path`, in the current scope.
    fn module_file_fact(
        &self,
        item: &syn::ItemMod,
        module_key: String,
        path: String,
    ) -> ModuleFileFact {
        ModuleFileFact {
            module_key,
            path,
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
            test_only: self.test_only_file
                || self.test_only_depth > 0
                || test_only_attrs(&item.attrs),
            cfg: self.conditions_at(item.ident.span().start()),
        }
    }

    pub(super) fn record_static(&mut self, item: &ItemStatic) {
        if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
            self.bump_escape("static_mut", item.static_token.span);
        }
    }

    pub(super) fn record_struct(&mut self, item: &ItemStruct) {
        let (shape, field_count) = match &item.fields {
            Fields::Named(fields) => ("named", fields.named.len()),
            Fields::Unnamed(fields) => ("tuple", fields.unnamed.len()),
            Fields::Unit => ("unit", 0),
        };
        let fact = TypeFact {
            shape: shape.to_string(),
            field_count,
            ..self.type_fact(&item.ident, item.struct_token.span, item.span(), "struct")
        };
        self.types.push(fact);
    }

    /// Records the method names an impl block or trait declares and the
    /// named fields a struct, enum or union declares: the names a method
    /// call or field access must have to reach the workspace.
    pub(super) fn declare_members(&mut self, item: &syn::Item) {
        let named = |fields: &Fields| -> Vec<String> {
            let names = fields.iter().filter_map(|field| field.ident.as_ref());
            names.map(ToString::to_string).collect()
        };
        match item {
            syn::Item::Struct(item) => self.declared_fields.extend(named(&item.fields)),
            syn::Item::Enum(item) => {
                for variant in &item.variants {
                    self.declared_fields.extend(named(&variant.fields));
                }
            }
            syn::Item::Union(item) => {
                let names = item
                    .fields
                    .named
                    .iter()
                    .filter_map(|field| field.ident.as_ref());
                self.declared_fields.extend(names.map(ToString::to_string));
            }
            syn::Item::Impl(item) => {
                let methods = item.items.iter().filter_map(|member| match member {
                    ImplItem::Fn(method) => Some(method.sig.ident.to_string()),
                    _ => None,
                });
                self.declared_methods.extend(methods);
            }
            syn::Item::Trait(item) => {
                let methods = item.items.iter().filter_map(|member| match member {
                    syn::TraitItem::Fn(method) => Some(method.sig.ident.to_string()),
                    _ => None,
                });
                self.declared_methods.extend(methods);
            }
            _ => {}
        }
    }

    pub(super) fn record_use(&mut self, item: &ItemUse) {
        let first = self.dependency_references.len();
        collect_use_tree(
            ("", None),
            &item.tree,
            &mut self.dependencies,
            &mut self.dependency_references,
            &mut self.escape_counts,
            &mut self.escape_locations,
        );
        let module = self.module_stack.join("::");
        for reference in &mut self.dependency_references[first..] {
            reference.inline_module.clone_from(&module);
        }
    }
}
