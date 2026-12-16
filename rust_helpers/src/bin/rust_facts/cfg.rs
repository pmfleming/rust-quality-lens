//! The `cfg` conditions code is compiled under, read from attributes.
//!
//! The helper does not decide whether a condition holds: that depends on the
//! target and features the lens measures for. It records each part of the
//! file an attribute makes conditional with the condition as written, and
//! gives each reference and module declaration the conditions of the parts
//! enclosing it, all of which must hold.
//!
//! `#[cfg(P)]` and `#![cfg(P)]` make the item, statement, expression, match
//! arm, field, field value or variant they are on conditional on `P`.
//! `#[cfg_attr(Q, cfg(P))]` applies `cfg(P)` only where `Q` holds, so it
//! makes its owner conditional on `any(not(Q), P)`; a `cfg_attr` that applies
//! no `cfg` makes nothing conditional. `cfg!(P)` is an expression whose value
//! depends on `P`: both branches of an `if cfg!(P)` are compiled, so it makes
//! nothing conditional. A predicate other than `name`, `name = "value"`,
//! `true`, `false`, `not(…)`, `all(…)` and `any(…)` is recorded as unparsed,
//! which the lens cannot evaluate.
use proc_macro2::{LineColumn, Span, TokenStream};
use serde::Serialize;
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Meta, Token};

/// A `cfg` predicate.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Cfg {
    /// `name`: an option that is set.
    Is(String),
    /// `name = "value"`.
    Equals(String, String),
    Not(Box<Cfg>),
    All(Vec<Cfg>),
    Any(Vec<Cfg>),
    /// A predicate the helper cannot read, as written.
    Unparsed(String),
}

/// The predicate of `cfg(…)`, or the first argument of `cfg_attr(…)`.
fn predicate(input: ParseStream) -> syn::Result<Cfg> {
    let name = input.call(syn::Ident::parse_any)?.to_string();
    if input.peek(Token![=]) {
        input.parse::<Token![=]>()?;
        return Ok(Cfg::Equals(name, input.parse::<syn::LitStr>()?.value()));
    }
    if !input.peek(syn::token::Paren) {
        return Ok(option(name));
    }
    let content;
    syn::parenthesized!(content in input);
    combination(&name, content.parse::<TokenStream>()?)
}

/// `name` alone: `true`, `false`, or an option that must be set.
fn option(name: String) -> Cfg {
    match name.as_str() {
        "true" => Cfg::All(Vec::new()),
        "false" => Cfg::Any(Vec::new()),
        _ => Cfg::Is(name),
    }
}

/// `name(tokens)`: `not`, `all` or `any` of the predicates `tokens` lists,
/// or a predicate the helper cannot read.
fn combination(name: &str, tokens: TokenStream) -> syn::Result<Cfg> {
    let parser =
        |input: ParseStream| Punctuated::<Cfg, Token![,]>::parse_terminated_with(input, predicate);
    let list = || {
        parser
            .parse2(tokens.clone())
            .map(|list| list.into_iter().collect())
    };
    Ok(match name {
        "not" => match <[Cfg; 1]>::try_from(list()?) {
            Ok([inner]) => Cfg::Not(Box::new(inner)),
            Err(_) => Cfg::Unparsed(format!("not({tokens})")),
        },
        "all" => Cfg::All(list()?),
        "any" => Cfg::Any(list()?),
        _ => Cfg::Unparsed(format!("{name}({tokens})")),
    })
}

/// The conditions `meta`, an attribute's content, puts its owner under.
fn meta_conditions(meta: &Meta) -> Vec<Cfg> {
    let Meta::List(list) = meta else {
        return Vec::new();
    };
    let unparsed = || Cfg::Unparsed(list.tokens.to_string());
    if list.path.is_ident("cfg") {
        let read = predicate.parse2(list.tokens.clone());
        return vec![read.unwrap_or_else(|_| unparsed())];
    }
    if !list.path.is_ident("cfg_attr") {
        return Vec::new();
    }
    let parsed = (|input: ParseStream| {
        let condition = predicate(input)?;
        input.parse::<Token![,]>()?;
        let applied = Punctuated::<Meta, Token![,]>::parse_terminated(input)?;
        Ok((condition, applied))
    })
    .parse2(list.tokens.clone());
    let Ok((condition, applied)) = parsed else {
        // Whether it applies a `cfg` is unknown, and so is its condition.
        let applies_cfg = list.tokens.to_string().contains("cfg");
        return applies_cfg.then(unparsed).into_iter().collect();
    };
    let unless = Cfg::Not(Box::new(condition));
    let applied = applied.iter().flat_map(meta_conditions);
    applied
        .map(|inner| Cfg::Any(vec![unless.clone(), inner]))
        .collect()
}

/// The conditions `attrs` put their owner under.
fn conditions<'a>(attrs: impl IntoIterator<Item = &'a Attribute>) -> Vec<Cfg> {
    let attrs = attrs.into_iter();
    attrs.flat_map(|attr| meta_conditions(&attr.meta)).collect()
}

/// A part of the file compiled only under `condition`.
struct Region {
    condition: Cfg,
    start: LineColumn,
    end: LineColumn,
}

/// The conditional parts of a file.
#[derive(Default)]
pub(super) struct Regions(Vec<Region>);

impl Regions {
    pub(super) fn of(file: &syn::File) -> Self {
        let mut regions = Self::default();
        regions.add(&file.attrs, file.span());
        regions.visit_file(file);
        regions
    }

    fn add<'a>(&mut self, attrs: impl IntoIterator<Item = &'a Attribute>, span: Span) {
        let found = conditions(attrs);
        if found.is_empty() {
            return;
        }
        let (start, end) = (span.start(), span.end());
        let regions = found.into_iter().map(|condition| Region {
            condition,
            start,
            end,
        });
        self.0.extend(regions);
    }

    /// The conditions of the parts enclosing `line` (from 1) and `column`
    /// (in characters, as spans count), all of which must hold; `None` when
    /// no part does.
    pub(super) fn at(&self, line: usize, column: usize) -> Option<Cfg> {
        let at = (line, column);
        let mut found = self
            .0
            .iter()
            .filter(|region| {
                let start = (region.start.line, region.start.column);
                start <= at && at < (region.end.line, region.end.column)
            })
            .map(|region| region.condition.clone())
            .collect::<Vec<_>>();
        match found.len() {
            0 => None,
            1 => found.pop(),
            _ => Some(Cfg::All(found)),
        }
    }
}

impl<'ast> Visit<'ast> for Regions {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.add(super::syntax::item_attributes(item), item.span());
        visit::visit_item(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.add(&item.attrs, item.span());
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.add(&item.attrs, item.span());
        visit::visit_impl_item_const(self, item);
    }

    fn visit_impl_item_type(&mut self, item: &'ast syn::ImplItemType) {
        self.add(&item.attrs, item.span());
        visit::visit_impl_item_type(self, item);
    }

    fn visit_impl_item_macro(&mut self, item: &'ast syn::ImplItemMacro) {
        self.add(&item.attrs, item.span());
        visit::visit_impl_item_macro(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        self.add(&item.attrs, item.span());
        visit::visit_trait_item_fn(self, item);
    }

    fn visit_trait_item_const(&mut self, item: &'ast syn::TraitItemConst) {
        self.add(&item.attrs, item.span());
        visit::visit_trait_item_const(self, item);
    }

    fn visit_trait_item_type(&mut self, item: &'ast syn::TraitItemType) {
        self.add(&item.attrs, item.span());
        visit::visit_trait_item_type(self, item);
    }

    fn visit_trait_item_macro(&mut self, item: &'ast syn::TraitItemMacro) {
        self.add(&item.attrs, item.span());
        visit::visit_trait_item_macro(self, item);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        self.add(&local.attrs, local.span());
        visit::visit_local(self, local);
    }

    fn visit_stmt_macro(&mut self, statement: &'ast syn::StmtMacro) {
        self.add(&statement.attrs, statement.span());
        visit::visit_stmt_macro(self, statement);
    }

    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        let mut own = OwnAttributes::default();
        own.visit_expr(expression);
        if !own.found.is_empty() {
            self.add(own.found, expression.span());
        }
        visit::visit_expr(self, expression);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.add(&arm.attrs, arm.span());
        visit::visit_arm(self, arm);
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        self.add(&field.attrs, field.span());
        visit::visit_field(self, field);
    }

    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        self.add(&field.attrs, field.span());
        visit::visit_field_value(self, field);
    }

    fn visit_variant(&mut self, variant: &'ast syn::Variant) {
        self.add(&variant.attrs, variant.span());
        visit::visit_variant(self, variant);
    }
}

/// The outer attributes of one expression, not of what it contains. syn's
/// visitor reaches an expression's own attributes before its parts; this
/// one goes no further than the expression's first level and skips the
/// blocks, arms, fields, patterns, types and macros there.
#[derive(Default)]
struct OwnAttributes<'ast> {
    entered: bool,
    found: Vec<&'ast Attribute>,
}

impl<'ast> Visit<'ast> for OwnAttributes<'ast> {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.found.push(attr);
    }

    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        if !self.entered {
            self.entered = true;
            visit::visit_expr(self, expression);
        }
    }

    fn visit_block(&mut self, _: &'ast syn::Block) {}

    fn visit_arm(&mut self, _: &'ast syn::Arm) {}

    fn visit_field_value(&mut self, _: &'ast syn::FieldValue) {}

    fn visit_pat(&mut self, _: &'ast syn::Pat) {}

    fn visit_type(&mut self, _: &'ast syn::Type) {}

    fn visit_macro(&mut self, _: &'ast syn::Macro) {}
}
