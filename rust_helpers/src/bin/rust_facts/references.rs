//! Which paths, method calls and field accesses are dependency references,
//! including those written in the arguments of a macro call.
//!
//! An expression path is a reference when it has a leading `::`, more than
//! one segment, or starts with `crate`, `self` or `super`; a bare name is a
//! local or an import, which its `use` already records. A type path is a
//! reference when it has a leading `::` or more than one segment, and so is
//! the type of a qualified path's `<T as Trait>`. A macro's own path is a
//! reference. Each is positioned at its last segment, where the resolver
//! finds the item it names.
//!
//! A method call (`value.name(…)`) and a named field access (`value.name`)
//! are references too, positioned at the name; which declaration they reach
//! depends on the receiver's type, which only the resolver knows. A
//! positional field (`value.0`) is not recorded: it has no name that could
//! tell a field of the workspace from one of a tuple, which has no
//! declaration at all.
//!
//! Macro arguments are tokens to the parser. When they parse as a
//! comma-separated list of expressions, as those of `vec!`, `format!` or
//! `assert_eq!` do, the paths, method calls and field accesses in them are
//! references like any other; other macro bodies, such as `json!` objects or
//! `macro_rules!` rules, are not read.
use super::syntax::{path_to_string, type_dependency_string};
use proc_macro2::Span;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, ExprField, ExprMethodCall, ExprPath, Token, TypePath};

/// The position of `path`'s last segment, where it is resolved.
fn last_segment(path: &syn::Path) -> Span {
    path.segments
        .last()
        .map_or_else(|| path.span(), |segment| segment.ident.span())
}

/// The reference an expression path makes, if any.
pub(super) fn expression_reference(path: &syn::Path) -> Option<(String, Span)> {
    let first = path.segments.first().map(|segment| &segment.ident);
    let qualified = path.leading_colon.is_some()
        || path.segments.len() > 1
        || first.is_some_and(|name| name == "crate" || name == "self" || name == "super");
    qualified.then(|| (path_to_string(path), last_segment(path)))
}

/// The references a type path makes: the type of its `<T as Trait>`
/// qualifier, and the path itself when qualified.
pub(super) fn type_references(path: &TypePath) -> Vec<(String, Span)> {
    let mut references = Vec::new();
    if let Some(qself) = &path.qself
        && let Some(value) = type_dependency_string(&qself.ty)
    {
        references.push((value, qself.ty.span()));
    }
    if path.path.leading_colon.is_some() || path.path.segments.len() > 1 {
        references.push((path_to_string(&path.path), last_segment(&path.path)));
    }
    references
}

/// The reference a macro call's path makes.
pub(super) fn macro_reference(mac: &syn::Macro) -> (String, Span) {
    (path_to_string(&mac.path), last_segment(&mac.path))
}

/// The name of the method a call calls, at its position.
pub(super) fn method_call(call: &ExprMethodCall) -> (String, Span) {
    (call.method.to_string(), call.method.span())
}

/// The name of the field an access reads, at its position; `None` for a
/// positional field.
pub(super) fn field_access(access: &ExprField) -> Option<(String, Span)> {
    match &access.member {
        syn::Member::Named(name) => Some((name.to_string(), name.span())),
        syn::Member::Unnamed(_) => None,
    }
}

/// What the arguments of `mac` refer to, in source order, including the
/// macro calls nested in them; nothing when the arguments are not a list of
/// expressions.
pub(super) fn macro_arguments(mac: &syn::Macro) -> MacroArguments {
    let mut arguments = MacroArguments::default();
    arguments.read(mac);
    arguments
}

/// What the arguments of a macro call refer to.
#[derive(Default)]
pub(super) struct MacroArguments {
    /// Paths, recorded as [`expression_reference`], [`type_references`]
    /// and [`macro_reference`] record them.
    pub(super) references: Vec<(String, Span)>,
    /// Method calls, as [`method_call`] records them.
    pub(super) method_calls: Vec<(String, Span)>,
    /// Named field accesses, as [`field_access`] records them.
    pub(super) field_accesses: Vec<(String, Span)>,
}

impl MacroArguments {
    fn read(&mut self, mac: &syn::Macro) {
        let parser = Punctuated::<Expr, Token![,]>::parse_terminated;
        if let Ok(arguments) = mac.parse_body_with(parser) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }
}

impl<'ast> Visit<'ast> for MacroArguments {
    fn visit_expr_path(&mut self, expression: &'ast ExprPath) {
        self.references
            .extend(expression_reference(&expression.path));
        visit::visit_expr_path(self, expression);
    }

    fn visit_type_path(&mut self, path: &'ast TypePath) {
        self.references.extend(type_references(path));
        visit::visit_type_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        self.method_calls.push(method_call(call));
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_field(&mut self, access: &'ast ExprField) {
        self.field_accesses.extend(field_access(access));
        visit::visit_expr_field(self, access);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.references.push(macro_reference(mac));
        self.read(mac);
    }
}
