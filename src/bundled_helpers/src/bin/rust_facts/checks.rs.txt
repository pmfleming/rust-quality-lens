//! What a function body checks, and the functions it calls by path: the
//! syntax test-quality joins to credit a test that checks through helpers.
//!
//! A check is a macro whose name contains `assert` or `snapshot`, an
//! `ensure!`, `ensure_eq!` or `ensure_ne!` macro, or a call to a function
//! named `assert_*`. A call is recorded as `qualifier::name` or, for a bare
//! name the file does not import, `name`; the qualifier is the last segment
//! before the name, after the file's imports are applied. Method calls, calls
//! inside macros, and bare calls of a parameter or of a closure bound with
//! `let` are not recorded. Items declared in the body are their own.
use super::syntax::{join_path, path_to_string};
use std::collections::{BTreeMap, BTreeSet};
use syn::visit::{self, Visit};
use syn::{ExprCall, Item, Pat, UseTree};

/// The names a file's `use` declarations bind, anywhere in the file, each
/// mapped to the `qualifier::name` it imports, or to `None` when two
/// declarations bind it to different items; and every full path each name
/// is imported from, which dependency resolution reads paths through.
#[derive(Default)]
pub(super) struct Imports {
    calls: BTreeMap<String, Option<String>>,
    /// (name, full path, inline module of the declaration).
    paths: BTreeSet<(String, String, String)>,
    /// The inline modules enclosing the visit.
    modules: Vec<String>,
}

impl Imports {
    pub(super) fn of(file: &syn::File) -> Self {
        let mut imports = Self::default();
        imports.visit_file(file);
        imports
    }

    /// Each name a `use` binds with the full path it imports, as written:
    /// `use super::{flow, Pair as P}` gives (`flow`, `super::flow`) and
    /// (`P`, `super::Pair`), each with the inline module the declaration is
    /// in (empty at the file's top level). Glob imports bind no name.
    pub(super) fn names(&self) -> Vec<super::ImportedName> {
        let names = self
            .paths
            .iter()
            .map(|(name, path, module)| super::ImportedName {
                name: name.clone(),
                path: path.clone(),
                inline_module: module.clone(),
            });
        names.collect()
    }

    fn bind(&mut self, prefix: &str, tree: &UseTree) {
        let (local, name) = match tree {
            UseTree::Path(path) => {
                return self.bind(&join_path(prefix, &path.ident.to_string()), &path.tree);
            }
            UseTree::Group(group) => {
                for tree in &group.items {
                    self.bind(prefix, tree);
                }
                return;
            }
            UseTree::Glob(_) => return,
            UseTree::Name(name) => (name.ident.to_string(), name.ident.to_string()),
            UseTree::Rename(rename) => (rename.rename.to_string(), rename.ident.to_string()),
        };
        self.bind_path(prefix, &local, &name);
        let qualifier = prefix.rsplit("::").next().unwrap_or_default();
        let item = format!("{qualifier}::{name}");
        let bound = self
            .calls
            .entry(local)
            .or_insert_with(|| Some(item.clone()));
        if bound.as_ref() != Some(&item) {
            *bound = None;
        }
    }

    /// Records that `local` names `prefix::name`; `self` names the prefix
    /// itself (`use a::b::{self}` binds `b`).
    fn bind_path(&mut self, prefix: &str, local: &str, name: &str) {
        let (local, path) = match (local, name) {
            (_, "self") if prefix.is_empty() => return,
            ("self", "self") => (prefix.rsplit("::").next().unwrap_or(prefix), prefix.into()),
            (_, "self") => (local, prefix.to_string()),
            _ => (local, join_path(prefix, name)),
        };
        let module = self.modules.join("::");
        self.paths.insert((local.to_string(), path, module));
    }

    /// The key of a call of `path`; `None` when an import makes it ambiguous.
    fn call_key(&self, path: &syn::Path) -> Option<String> {
        let mut segments = path
            .segments
            .iter()
            .rev()
            .map(|part| part.ident.to_string());
        let name = segments.next()?;
        let Some(qualifier) = segments.next() else {
            return self.calls.get(&name).cloned().unwrap_or(Some(name));
        };
        let qualifier = match (path.segments.len(), self.calls.get(&qualifier)) {
            (2, Some(imported)) => imported.as_deref()?.rsplit("::").next()?.to_string(),
            _ => qualifier,
        };
        Some(format!("{qualifier}::{name}"))
    }
}

impl<'ast> Visit<'ast> for Imports {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.bind("", &item.tree);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let inline = module.content.is_some();
        if inline {
            self.modules.push(module.ident.to_string());
        }
        visit::visit_item_mod(self, module);
        if inline {
            self.modules.pop();
        }
    }
}

/// The checks, calls and recorded call keys of one function body.
pub(super) struct BodyChecks<'a> {
    imports: &'a Imports,
    pub(super) check_count: usize,
    pub(super) call_count: usize,
    /// Call keys in the order of the calls, repeated calls included.
    pub(super) calls: Vec<String>,
    /// Parameters and closures bound with `let`, which a bare call names
    /// instead of a function.
    callables: BTreeSet<String>,
}

impl<'a> BodyChecks<'a> {
    pub(super) fn of(imports: &'a Imports, signature: &syn::Signature, body: &syn::Block) -> Self {
        let mut checks = Self {
            imports,
            check_count: 0,
            call_count: 0,
            calls: Vec::new(),
            callables: BTreeSet::new(),
        };
        for input in &signature.inputs {
            if let syn::FnArg::Typed(typed) = input {
                checks.bind(&typed.pat);
            }
        }
        checks.visit_block(body);
        checks
    }

    /// The distinct call keys, when the body has no check of its own; a
    /// function that checks needs no more to be credited.
    pub(super) fn helper_calls(&self) -> Vec<String> {
        if self.check_count > 0 {
            return Vec::new();
        }
        let distinct = self.calls.iter().cloned().collect::<BTreeSet<_>>();
        distinct.into_iter().collect()
    }

    fn bind(&mut self, pattern: &Pat) {
        match pattern {
            Pat::Ident(ident) => {
                self.callables.insert(ident.ident.to_string());
            }
            Pat::Type(typed) => self.bind(&typed.pat),
            _ => {}
        }
    }

    fn record_call(&mut self, path: &syn::Path) {
        let bare = path.segments.len() == 1 && path.leading_colon.is_none();
        if bare && self.callables.contains(&path_to_string(path)) {
            return;
        }
        if let Some(key) = self.imports.call_key(path) {
            self.calls.push(key);
        }
    }
}

/// Whether a macro at `path` checks: its name contains `assert` or
/// `snapshot`, or its last segment is `ensure`, `ensure_eq` or `ensure_ne`.
fn checks(path: &syn::Path) -> bool {
    let name = path_to_string(path);
    let last = path.segments.last().map(|part| part.ident.to_string());
    name.contains("assert")
        || name.contains("snapshot")
        || matches!(last.as_deref(), Some("ensure" | "ensure_eq" | "ensure_ne"))
}

impl<'ast> Visit<'ast> for BodyChecks<'_> {
    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        if checks(&item.path) {
            self.check_count += 1;
            self.call_count += usize::from(item.tokens.to_string().contains('('));
        } else {
            self.call_count += 1;
        }
        visit::visit_macro(self, item);
    }

    fn visit_expr_call(&mut self, expression: &'ast ExprCall) {
        self.call_count += 1;
        if let syn::Expr::Path(path) = expression.func.as_ref() {
            let last = path.path.segments.last();
            if last.is_some_and(|segment| segment.ident.to_string().starts_with("assert_")) {
                self.check_count += 1;
            } else {
                self.record_call(&path.path);
            }
        }
        visit::visit_expr_call(self, expression);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        self.call_count += 1;
        visit::visit_expr_method_call(self, expression);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        let closure = local
            .init
            .as_ref()
            .is_some_and(|init| matches!(init.expr.as_ref(), syn::Expr::Closure(_)));
        if closure {
            self.bind(&local.pat);
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        closure.inputs.iter().for_each(|input| self.bind(input));
        visit::visit_expr_closure(self, closure);
    }

    // A function declared in the body is a helper of its own, not the body's
    // checks or calls.
    fn visit_item(&mut self, _item: &'ast Item) {}
}
