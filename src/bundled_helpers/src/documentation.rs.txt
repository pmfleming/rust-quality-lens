//! Authored documentation evidence, not rustdoc reachability or macro expansion.
use proc_macro2::Span;
use serde::Serialize;
use std::collections::BTreeMap;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Item, Lit, Meta, Visibility};

/// Literal prose and explicit uncertainty extracted from an item's attributes.
#[derive(Default)]
pub struct Docs {
    /// Explicit `doc(hidden)` excludes an item and its descendants from inventory.
    pub hidden: bool,
    /// Nonliteral or conditional documentation cannot be evaluated here.
    pub unknown: bool,
    text: String,
}

impl Docs {
    /// Read literal doc attributes; metadata such as `doc(alias)` is not prose.
    pub fn from_attrs(attrs: &[Attribute]) -> Self {
        let mut docs = Self::default();
        for attr in attrs {
            if attr.path().is_ident("cfg_attr") {
                // The predicate can alter documentation, visibility or expansion.
                docs.unknown = true;
            }
            if !attr.path().is_ident("doc") {
                continue;
            }
            docs.add_attribute(attr);
        }
        docs
    }

    fn add_attribute(&mut self, attr: &Attribute) {
        match &attr.meta {
            Meta::NameValue(value) => self.add_value(&value.value, attr),
            Meta::List(list) => match doc_options(list) {
                Some(hidden) => self.hidden |= hidden,
                None => self.unknown = true,
            },
            _ => self.unknown = true,
        }
    }

    fn add_value(&mut self, value: &Expr, attr: &Attribute) {
        let Expr::Lit(literal) = value else {
            self.unknown = true;
            return;
        };
        let Lit::Str(text) = &literal.lit else {
            self.unknown = true;
            return;
        };
        self.text.push_str(&doc_text(&text.value(), attr));
        self.text.push('\n');
    }

    /// Whether visible, literal documentation contains non-whitespace prose.
    pub fn documented(&self) -> bool {
        !self.hidden && !without_html_comments(&self.text).trim().is_empty()
    }

    /// Whether a Markdown Safety heading has content before the next heading.
    ///
    /// ATX and setext headings are recognized outside fenced/indented code.
    /// This establishes a written section, not the correctness of its contract.
    pub fn safety_section(&self) -> bool {
        let text = without_html_comments(&self.text);
        let lines = text.lines().collect::<Vec<_>>();
        let mut section = SafetySection::default();
        lines
            .iter()
            .enumerate()
            .any(|(index, raw)| section.observe(raw, lines.get(index + 1).copied()))
    }
}

fn doc_options(list: &syn::MetaList) -> Option<bool> {
    let nested = list
        .parse_args_with(syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated)
        .ok()?;
    Some(nested.iter().any(|meta| meta.path().is_ident("hidden")))
}

#[derive(Default)]
struct SafetySection {
    fenced: Option<(char, usize)>,
    active: bool,
}

impl SafetySection {
    fn observe(&mut self, raw: &str, next: Option<&str>) -> bool {
        let line = raw.trim();
        if let Some(open) = self.fenced {
            return self.observe_fenced(line, open);
        }
        if indented(raw) {
            return self.active && code_content(line);
        }
        if let Some(marker) = fence(line) {
            self.fenced = Some(marker);
            return false;
        }
        if let Some(title) = heading(line, next) {
            self.active = title.eq_ignore_ascii_case("safety");
            return false;
        }
        self.active && section_content(line)
    }

    fn observe_fenced(&mut self, line: &str, open: (char, usize)) -> bool {
        if closes_fence(line, open) {
            self.fenced = None;
            return false;
        }
        self.active && !line.is_empty()
    }
}

fn indented(line: &str) -> bool {
    line.starts_with("    ") || line.starts_with('\t')
}
fn code_content(line: &str) -> bool {
    !line.is_empty() && !line.starts_with('#')
}
fn section_content(line: &str) -> bool {
    !line.is_empty() && !line.chars().all(|c| c == '-' || c == '=')
}
fn heading<'a>(line: &'a str, next: Option<&str>) -> Option<&'a str> {
    atx_heading(line).or_else(|| next.filter(|next| setext_underline(next)).map(|_| line))
}
fn setext_underline(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3 && (line.chars().all(|c| c == '=') || line.chars().all(|c| c == '-'))
}
fn closes_fence(line: &str, (marker, length): (char, usize)) -> bool {
    fence(line).is_some_and(|(closing, count)| {
        closing == marker && count >= length && line[count..].trim().is_empty()
    })
}

fn doc_text(text: &str, attr: &Attribute) -> String {
    let block = attr
        .span()
        .source_text()
        .is_some_and(|source| source.starts_with("/**") || source.starts_with("/*!"));
    if block {
        text.lines()
            .map(|line| {
                let trimmed = line.trim_start();
                trimmed
                    .strip_prefix('*')
                    .and_then(|rest| rest.strip_prefix(' '))
                    .unwrap_or(line)
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        text.into()
    }
}

fn fence(line: &str) -> Option<(char, usize)> {
    let marker = line.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let count = line.chars().take_while(|c| *c == marker).count();
    (count >= 3).then_some((marker, count))
}

fn atx_heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) || !line[hashes..].starts_with(char::is_whitespace) {
        return None;
    }
    let title = line[hashes..].trim();
    let without_hashes = title.trim_end_matches('#');
    Some(if without_hashes.ends_with(char::is_whitespace) {
        without_hashes.trim_end()
    } else {
        title
    })
}

fn without_html_comments(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        result.push_str(before);
        let Some((_, tail)) = after.split_once("-->") else {
            return result;
        };
        rest = tail;
    }
    result.push_str(rest);
    result
}

/// Counts observed syntactically public items, excluding explicitly hidden trees.
#[derive(Default, Serialize)]
pub struct Inventory {
    /// Observed public declarations and inherited public members, excluding hidden trees.
    pub public_api_count: usize,
    /// Observed items with nonempty literal prose; not a generated/reachable API total.
    pub documented_public_api_count: usize,
    /// Nonempty visible literal documentation on the parsed file's inner attributes.
    pub has_crate_docs: bool,
    /// Whether the parsed file is explicitly hidden, including its descendants.
    pub documentation_hidden: bool,
    /// Whether the file's documentation attributes need conditional/macro evaluation.
    pub crate_documentation_unknown: bool,
    /// Source-local reasons observed counts cannot establish complete documentation totals.
    pub documentation_limitations: Vec<String>,
    /// Observed non-test public obligations, separate from diagnostic/structural counts.
    pub production_public_api_count: usize,
    /// Non-test obligations with known literal documentation.
    pub production_documented_public_api_count: usize,
    /// Uncertainty specifically within the non-test authored documentation scope.
    pub production_documentation_limitations: Vec<String>,
    /// File-level attributes syntactically require a test build.
    pub documentation_test_scope: bool,
    #[serde(skip)]
    test_scope: bool,
    #[serde(skip)]
    module: Vec<String>,
    #[serde(skip)]
    owners: BTreeMap<String, Option<bool>>,
    #[serde(skip)]
    members_public: bool,
    #[serde(skip)]
    inherent_impl: bool,
    /// Names the file defines with `macro_rules!`, which shadow the item
    /// macros whose output is known.
    #[serde(skip)]
    local_macros: std::collections::HashSet<String>,
}

impl Inventory {
    /// Inventory one parsed file. Out-of-line hidden parents require a file join.
    pub fn collect(file: &syn::File) -> Self {
        let docs = Docs::from_attrs(&file.attrs);
        let mut inventory = Self {
            local_macros: crate::expansion::local_macro_names(file),
            has_crate_docs: docs.documented(),
            documentation_hidden: docs.hidden,
            crate_documentation_unknown: docs.unknown,
            documentation_test_scope: test_only(&file.attrs),
            test_scope: test_only(&file.attrs),
            ..Self::default()
        };
        inventory.note(&docs, file.span());
        inventory.owners = Owners::collect(file);
        if !docs.hidden {
            inventory.visit_file(file);
        }
        inventory.documentation_limitations.sort();
        inventory.documentation_limitations.dedup();
        inventory.production_documentation_limitations.sort();
        inventory.production_documentation_limitations.dedup();
        inventory
    }

    fn note(&mut self, docs: &Docs, span: Span) {
        if docs.unknown {
            self.limit(format!(
                "line {}: conditional/nonliteral documentation or scope requires expansion",
                span.start().line
            ));
        }
    }

    fn limit(&mut self, reason: String) {
        if !self.test_scope {
            self.production_documentation_limitations
                .push(reason.clone());
        }
        self.documentation_limitations.push(reason);
    }

    fn with_scope(&mut self, attrs: &[Attribute], visit: impl FnOnce(&mut Self)) {
        let previous = self.test_scope;
        self.test_scope |= test_only(attrs);
        visit(self);
        self.test_scope = previous;
    }

    fn count(&mut self, attrs: &[Attribute], public: bool) {
        self.with_scope(attrs, |this| this.count_in_scope(attrs, public));
    }

    fn count_in_scope(&mut self, attrs: &[Attribute], public: bool) {
        let docs = Docs::from_attrs(attrs);
        self.note(
            &docs,
            attrs
                .first()
                .map_or(Span::call_site(), syn::spanned::Spanned::span),
        );
        if public && !docs.hidden {
            self.public_api_count += 1;
            self.documented_public_api_count += usize::from(docs.documented());
            if !self.test_scope {
                self.production_public_api_count += 1;
                self.production_documented_public_api_count += usize::from(docs.documented());
            }
        }
    }

    fn item(&mut self, item: &Item) {
        let (attrs, visibility) = item_metadata(item);
        let docs = Docs::from_attrs(attrs);
        self.note(&docs, item.span());
        if docs.hidden {
            return;
        }
        if let Some(visibility) = visibility {
            self.count(attrs, matches!(visibility, Visibility::Public(_)));
        } else if matches!(item, Item::Macro(item) if item.attrs.iter().any(|attr| attr.path().is_ident("macro_export")))
        {
            self.count(attrs, true);
        }
        let members = self.members_public;
        self.members_public = visibility.is_some_and(|vis| matches!(vis, Visibility::Public(_)));
        visit::visit_item(self, item);
        self.members_public = members;
    }
}

use syn::spanned::Spanned;
impl<'ast> Visit<'ast> for Inventory {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        let helper = attr
            .path()
            .get_ident()
            .is_some_and(|name| crate::expansion::inert_helper(&name.to_string()));
        if !inert_attribute(attr) && !helper && !crate::expansion::known_derive(attr) {
            self.limit(format!(
                "line {}: attribute/derive expansion may generate documentation or public items",
                attr.span().start().line
            ));
        }
    }

    fn visit_item(&mut self, item: &'ast Item) {
        self.with_scope(item_metadata(item).0, |this| this.item(item));
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        within_module(self, |this| &mut this.module, item);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let syn::Type::Path(path) = item.self_ty.as_ref() {
            let owner = owner_path(&self.module, &path.path);
            match owner.as_ref().and_then(|owner| self.owners.get(owner)).copied().flatten() {
                Some(true) => return,
                Some(false) => {},
                None if item.trait_.is_none() => self.limit(format!("line {}: impl owner hidden status requires nonlocal/alias or ambiguous type resolution", item.span().start().line)),
                None => {},
            }
        }
        let previous = self.inherent_impl;
        self.inherent_impl = item.trait_.is_none();
        visit::visit_item_impl(self, item);
        self.inherent_impl = previous;
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if !self.inherent_impl {
            return;
        }
        let (attrs, vis) = match item {
            syn::ImplItem::Fn(item) => (&item.attrs, &item.vis),
            syn::ImplItem::Const(item) => (&item.attrs, &item.vis),
            syn::ImplItem::Type(item) => (&item.attrs, &item.vis),
            _ => {
                visit::visit_impl_item(self, item);
                return;
            }
        };
        self.with_scope(attrs, |this| {
            this.count(attrs, matches!(vis, Visibility::Public(_)));
            if !Docs::from_attrs(attrs).hidden {
                visit::visit_impl_item(this, item);
            }
        });
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        let attrs = match item {
            syn::TraitItem::Fn(item) => &item.attrs,
            syn::TraitItem::Const(item) => &item.attrs,
            syn::TraitItem::Type(item) => &item.attrs,
            _ => {
                visit::visit_trait_item(self, item);
                return;
            }
        };
        self.with_scope(attrs, |this| {
            this.count(attrs, this.members_public);
            if !Docs::from_attrs(attrs).hidden {
                visit::visit_trait_item(this, item);
            }
        });
    }

    fn visit_variant(&mut self, variant: &'ast syn::Variant) {
        self.with_scope(&variant.attrs, |this| {
            this.count(&variant.attrs, this.members_public);
            if Docs::from_attrs(&variant.attrs).hidden {
                return;
            }
            for field in &variant.fields {
                this.count(&field.attrs, this.members_public);
            }
        });
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        self.count(
            &field.attrs,
            self.members_public && matches!(field.vis, Visibility::Public(_)),
        );
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let path = mac
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");
        let private = crate::expansion::trusted_item_macro(&path, &self.local_macros)
            && crate::expansion::declares_no_public_item(&path, &mac.tokens);
        if !mac.path.is_ident("macro_rules")
            && !crate::expansion::generates_no_items(&path)
            && !private
        {
            self.limit(format!(
                "line {}: unexpanded macro may generate documentation or public items",
                mac.path.span().start().line
            ));
        }
        // Bodies of expression macros are opaque too, but are not API declarations.
    }

    // Expression and statement macros expand inside a block: whatever they
    // generate is block-scoped, never documentation or public API.
    fn visit_expr_macro(&mut self, _: &'ast syn::ExprMacro) {}

    fn visit_stmt_macro(&mut self, _: &'ast syn::StmtMacro) {}
}

/// Whether conditional/nonliteral docs or attribute expansion can change scope.
#[must_use]
pub fn scope_unknown(attrs: &[Attribute]) -> bool {
    Docs::from_attrs(attrs).unknown || attrs.iter().any(|attr| !inert_attribute(attr))
}
fn inert_attribute(attr: &Attribute) -> bool {
    let name = attr
        .path()
        .get_ident()
        .map(ToString::to_string)
        .unwrap_or_default();
    matches!(
        name.as_str(),
        "doc"
            | "cfg"
            | "cfg_attr"
            | "allow"
            | "expect"
            | "deny"
            | "forbid"
            | "repr"
            | "deprecated"
            | "must_use"
            | "non_exhaustive"
            | "recursion_limit"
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
            | "automatically_derived"
            | "test"
            | "ignore"
            | "should_panic"
    )
}

/// Syntactic test-only classification, not evaluation of arbitrary Cargo cfgs.
#[must_use]
pub fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if attr.path().is_ident("test") {
            return true;
        }
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<Meta>()
                .ok()
                .is_some_and(|meta| requires_test(&meta))
    })
}
fn requires_test(meta: &Meta) -> bool {
    match meta {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => {
            let Ok(parts) = list.parse_args_with(
                syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                return parts.iter().any(requires_test);
            }
            list.path.is_ident("any") && !parts.is_empty() && parts.iter().all(requires_test)
        }
        _ => false,
    }
}

/// The outer attributes of an item and, for an item that has one, its
/// visibility. `extern crate` items yield neither.
pub fn item_metadata(item: &Item) -> (&[Attribute], Option<&Visibility>) {
    match item {
        Item::Const(i) => (&i.attrs, Some(&i.vis)),
        Item::Enum(i) => (&i.attrs, Some(&i.vis)),
        Item::Fn(i) => (&i.attrs, Some(&i.vis)),
        Item::Mod(i) => (&i.attrs, Some(&i.vis)),
        Item::Static(i) => (&i.attrs, Some(&i.vis)),
        Item::Struct(i) => (&i.attrs, Some(&i.vis)),
        Item::Trait(i) => (&i.attrs, Some(&i.vis)),
        Item::TraitAlias(i) => (&i.attrs, Some(&i.vis)),
        Item::Type(i) => (&i.attrs, Some(&i.vis)),
        Item::Union(i) => (&i.attrs, Some(&i.vis)),
        Item::Use(i) => (&i.attrs, Some(&i.vis)),
        Item::Impl(i) => (&i.attrs, None),
        Item::Macro(i) => (&i.attrs, None),
        Item::ForeignMod(i) => (&i.attrs, None),
        _ => (&[], None),
    }
}

fn owner_path(module: &[String], path: &syn::Path) -> Option<String> {
    if path.leading_colon.is_some() {
        return None;
    }
    let mut base = module.to_vec();
    let mut parts = path
        .segments
        .iter()
        .map(|part| part.ident.to_string())
        .peekable();
    if parts.peek().is_some_and(|part| part == "crate") {
        base.clear();
        parts.next();
    }
    if parts.peek().is_some_and(|part| part == "self") {
        parts.next();
    }
    while parts.peek().is_some_and(|part| part == "super") {
        base.pop()?;
        parts.next();
    }
    base.extend(parts);
    Some(base.join("::"))
}

#[derive(Default)]
struct Owners {
    names: BTreeMap<String, Option<bool>>,
    module: Vec<String>,
    hidden: bool,
}
impl Owners {
    fn collect(file: &syn::File) -> BTreeMap<String, Option<bool>> {
        let mut collector = Self::default();
        collector.visit_file(file);
        collector.names
    }
}
impl<'ast> Visit<'ast> for Owners {
    fn visit_item(&mut self, item: &'ast Item) {
        let previous = self.hidden;
        self.hidden |= Docs::from_attrs(item_metadata(item).0).hidden;
        {
            let ident = match item {
                Item::Struct(i) => Some(&i.ident),
                Item::Enum(i) => Some(&i.ident),
                Item::Union(i) => Some(&i.ident),
                Item::Type(i) => Some(&i.ident),
                _ => None,
            };
            if let Some(ident) = ident {
                let name = self
                    .module
                    .iter()
                    .cloned()
                    .chain(std::iter::once(ident.to_string()))
                    .collect::<Vec<_>>()
                    .join("::");
                let hidden = if !self.hidden && matches!(item, Item::Type(_)) {
                    None
                } else {
                    Some(self.hidden)
                };
                self.names
                    .entry(name)
                    .and_modify(|known| *known = None)
                    .or_insert(hidden);
            }
        }
        visit::visit_item(self, item);
        self.hidden = previous;
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        within_module(self, |this| &mut this.module, item);
    }
}

/// Visits a module's items with its name on the visitor's module path.
fn within_module<'ast, V: Visit<'ast>>(
    visitor: &mut V,
    path: fn(&mut V) -> &mut Vec<String>,
    item: &'ast syn::ItemMod,
) {
    path(visitor).push(item.ident.to_string());
    visit::visit_item_mod(visitor, item);
    path(visitor).pop();
}
