use super::{Pair, flow};
use serde_json::{Value, json};
use syn::{
    Expr,
    spanned::Spanned,
    visit::{self, Visit},
};

pub(super) fn receiver_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Path(path)
            if path.qself.is_none()
                && path.path.leading_colon.is_none()
                && path.path.segments.len() == 1
                && path.path.segments[0].arguments.is_empty() =>
        {
            Some(path.path.segments[0].ident.to_string())
        }
        Expr::Field(field) => match &field.member {
            syn::Member::Named(name) => Some(format!("{}.{name}", receiver_name(&field.base)?)),
            _ => None,
        },
        Expr::Paren(paren) => receiver_name(&paren.expr),
        Expr::Group(group) => receiver_name(&group.expr),
        _ => None,
    }
}

pub(super) fn location(span: proc_macro2::Span) -> Value {
    json!({"line":span.start().line,"column":span.start().column + 1})
}

pub(super) fn functions(pair: &Pair, file: &syn::File) -> (Vec<Value>, Vec<String>) {
    let mut visitor = Functions {
        pair,
        rows: Vec::new(),
        conditional: conditional(&file.attrs),
        unknown: Vec::new(),
    };
    visitor.visit_file(file);
    (visitor.rows, visitor.unknown)
}

fn conditional(attrs: &[syn::Attribute]) -> bool {
    // Only known inert attributes are safe without expansion/cfg evaluation.
    attrs.iter().any(|attr| {
        ![
            "doc",
            "allow",
            "warn",
            "deny",
            "forbid",
            "expect",
            "inline",
            "cold",
            "must_use",
            "deprecated",
            "track_caller",
            "test",
            "ignore",
        ]
        .iter()
        .any(|name| attr.path().is_ident(name))
    })
}

struct Functions<'a> {
    pair: &'a Pair,
    rows: Vec<Value>,
    conditional: bool,
    unknown: Vec<String>,
}

impl Functions<'_> {
    fn body(&mut self, sig: &syn::Signature, attrs: &[syn::Attribute], block: &syn::Block) {
        let mut sites = Sites {
            pair: self.pair,
            enter: Vec::new(),
            leave: Vec::new(),
            mentions: false,
            opaque: false,
            conditional: false,
        };
        sites.visit_block(block);
        let attributes_unknown = self.conditional || conditional(attrs) || sites.conditional;
        if !sites.mentions
            && !sites.opaque
            && !attributes_unknown
            && sites.enter.is_empty()
            && sites.leave.is_empty()
        {
            return;
        }
        let reason = if attributes_unknown {
            Some("conditional or transforming attributes inside/around function are not evaluated")
        } else if sig.asyncness.is_some() {
            Some("async cancellation and deferred execution are not modeled")
        } else {
            None
        };
        let mut report = flow::analyze(self.pair, block, reason);
        report["function"] = json!(sig.ident.to_string());
        report["line"] = json!(sig.ident.span().start().line);
        report["enter_sites"] = json!(sites.enter);
        report["leave_sites"] = json!(sites.leave);
        self.rows.push(report);
    }
}

impl<'ast> Visit<'ast> for Functions<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.body(&item.sig, &item.attrs, &item.block);
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_item_fn(self, item);
        self.conditional = old;
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.body(&item.sig, &item.attrs, &item.block);
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_impl_item_fn(self, item);
        self.conditional = old;
    }
    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.body(&item.sig, &item.attrs, block);
        }
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_trait_item_fn(self, item);
        self.conditional = old;
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_item_mod(self, item);
        self.conditional = old;
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_item_impl(self, item);
        self.conditional = old;
    }
    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        let old = self.conditional;
        self.conditional |= conditional(&item.attrs);
        visit::visit_item_trait(self, item);
        self.conditional = old;
    }
    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        self.unknown.push(format!(
            "line {}: item macro may define protocol sites; expansion is unavailable",
            item.span().start().line
        ));
    }
}

struct Sites<'a> {
    pair: &'a Pair,
    enter: Vec<Value>,
    leave: Vec<Value>,
    mentions: bool,
    opaque: bool,
    conditional: bool,
}
impl<'ast> Visit<'ast> for Sites<'_> {
    fn visit_item(&mut self, _item: &'ast syn::Item) {} // Nested functions have separate control flow.
    fn visit_macro(&mut self, _mac: &'ast syn::Macro) {
        self.opaque = true;
    }
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        self.conditional |= conditional(std::slice::from_ref(attr));
    }
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if receiver_name(expr).as_deref() == Some(&self.pair.receiver) {
            self.mentions = true;
        }
        visit::visit_expr(self, expr);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if receiver_name(&call.receiver).as_deref() == Some(&self.pair.receiver) {
            if call.method == self.pair.enter {
                self.enter.push(location(call.method.span()));
            } else if call.method == self.pair.leave {
                self.leave.push(location(call.method.span()));
            }
        }
        visit::visit_expr_method_call(self, call);
    }
}
