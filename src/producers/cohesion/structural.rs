//! Syntax-observed inherent-method relationships, not declaration-count cohesion.
use crate::schema::{TypeCohesion, TypeCohesionMethod};
use crate::{
    facts::{FileFacts, MacroContext, RunContext},
    util::{project_relative_path, round2},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// One analysed struct with its receiver methods.
pub(super) type Group = (TypeCohesion, Vec<TypeCohesionMethod>);

/// Structural cohesion rows and the artifact-level confidence.
pub(super) struct Structural {
    pub(super) types: Vec<TypeCohesion>,
    pub(super) methods: Vec<TypeCohesionMethod>,
    pub(super) confidence: Value,
}

pub(super) fn produce(root: &Path, context: &RunContext) -> Structural {
    let mut output = Structural {
        types: Vec::new(),
        methods: Vec::new(),
        confidence: Value::Null,
    };
    let mut reasons = Vec::new();
    for fact in context.source_facts.iter() {
        let path = project_relative_path(root, &fact.path);
        match std::fs::read_to_string(&fact.path)
            .ok()
            .and_then(|text| syn::parse_file(&text).ok())
        {
            Some(file) => {
                let unexpanded = unexpanded_item_macros(fact);
                let (groups, limitations) = analyze(&file, unexpanded.as_ref());
                reasons.extend(
                    limitations
                        .into_iter()
                        .map(|reason| format!("{path}: {reason}")),
                );
                for (mut row, methods) in groups {
                    row.path = path.clone();
                    row.module_id = fact.module_id.clone();
                    row.package_name = fact.package_name.clone();
                    row.target_name = fact.target_name.clone();
                    output.methods.extend(methods.into_iter().map(|mut method| {
                        method.path = path.clone();
                        method
                    }));
                    output.types.push(row);
                }
            }
            None => reasons.push(format!("{path}: source unreadable or not fully parseable")),
        }
    }
    if context.source_confidence()["complete"] != true {
        reasons.push("source inventory is incomplete".into());
    }
    output.confidence = confidence(&reasons);
    output
}

fn confidence(reasons: &[String]) -> Value {
    crate::measurement::evidence_confidence(
        "same_file_inherent_method_relationships",
        &["parseable_rust_source", "direct_receiver_accesses"],
        &[],
        reasons,
    )
}

#[derive(Default)]
struct Methods {
    fields: BTreeSet<String>,
    declaration_count: usize,
    methods: Vec<Method>,
    excluded_static_methods: usize,
    excluded_trait_methods: usize,
    reasons: BTreeSet<String>,
}

#[derive(Default)]
struct Method {
    name: String,
    line: usize,
    fields: BTreeSet<String>,
    calls: BTreeSet<String>,
    reasons: BTreeSet<String>,
}

/// Limitations found while collecting a file's items, and the lines of the
/// item macros the fact helper left unexpanded: an item macro whose output
/// it knows (such as `thread_local!`) declares no struct or impl. `None`
/// when the helper recorded no invocations; every item macro then counts.
struct Reasons<'a> {
    list: Vec<String>,
    unexpanded: Option<&'a BTreeSet<usize>>,
}

impl Reasons<'_> {
    /// Whether `item` may declare what cohesion groups: the helper left it
    /// unexpanded, or recorded nothing.
    fn unexpanded(&self, item: &syn::ItemMacro) -> bool {
        let path = &item.mac.path;
        let name = path
            .segments
            .last()
            .map_or_else(|| path.span(), |segment| segment.ident.span());
        self.unexpanded
            .is_none_or(|lines| lines.contains(&name.start().line))
    }
}

/// Lines of the item macros the fact helper left unexpanded in `fact`.
fn unexpanded_item_macros(fact: &FileFacts) -> Option<BTreeSet<usize>> {
    let invocations = fact.items.macro_invocations.as_ref()?;
    let items = invocations
        .iter()
        .filter(|invocation| matches!(invocation.kind, MacroContext::Item));
    Some(items.map(|invocation| invocation.line).collect())
}

fn analyze(file: &syn::File, unexpanded: Option<&BTreeSet<usize>>) -> (Vec<Group>, Vec<String>) {
    let mut groups = BTreeMap::new();
    let mut collected = Reasons {
        list: Vec::new(),
        unexpanded,
    };
    collect_items(
        &file.items,
        "",
        conditional(&file.attrs),
        &mut groups,
        &mut collected,
    );
    let mut reasons = collected.list;
    let mut rows = Vec::new();
    for (name, mut group) in groups {
        group.validate();
        reasons.extend(
            group
                .reasons
                .iter()
                .map(|reason| format!("{name}: {reason}")),
        );
        if !group.methods.is_empty() {
            rows.push(group_report(&name, &group));
        }
    }
    (rows, reasons)
}

fn conditional(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
}

fn type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path)
            if path.qself.is_none()
                && path.path.leading_colon.is_none()
                && path.path.segments.len() == 1 =>
        {
            path.path
                .segments
                .first()
                .map(|segment| segment.ident.to_string())
        }
        _ => None,
    }
}

fn qualified(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_string()
    } else {
        format!("{module}::{name}")
    }
}

fn collect_items(
    items: &[syn::Item],
    module: &str,
    conditional_parent: bool,
    groups: &mut BTreeMap<String, Methods>,
    reasons: &mut Reasons<'_>,
) {
    for item in items {
        match item {
            syn::Item::Mod(item) => {
                if let Some((_, items)) = &item.content {
                    collect_items(
                        items,
                        &qualified(module, &item.ident.to_string()),
                        conditional_parent || conditional(&item.attrs),
                        groups,
                        reasons,
                    );
                }
            }
            syn::Item::Struct(item) => {
                let group = groups
                    .entry(qualified(module, &item.ident.to_string()))
                    .or_default();
                group.add_struct(item, conditional_parent);
            }
            syn::Item::Impl(item) => {
                let Some(name) = type_name(&item.self_ty) else {
                    reasons.list.push("qualified or non-path impl ownership is outside same-module cohesion scope".into());
                    continue;
                };
                let group = groups.entry(qualified(module, &name)).or_default();
                group.add_impl(item, conditional_parent || conditional(&item.attrs));
            }
            syn::Item::Macro(item) if item.ident.is_none() && reasons.unexpanded(item) => {
                reasons
                    .list
                    .push("unexpanded item macro may contain declarations or impls".into());
            }
            _ => {}
        }
    }
}

impl Methods {
    fn validate(&mut self) {
        if self.methods.is_empty() {
            return;
        }
        if self.declaration_count != 1 {
            self.reasons
                .insert("local struct declaration is missing or ambiguous".into());
        }
        let names: BTreeSet<_> = self
            .methods
            .iter()
            .map(|method| method.name.as_str())
            .collect();
        if names.len() != self.methods.len() {
            self.reasons
                .insert("duplicate inherent method names (possibly cfg-dependent)".into());
        }
        for method in &self.methods {
            self.reasons.extend(method.reasons.iter().cloned());
            if !method.fields.is_subset(&self.fields) {
                self.reasons.insert("receiver field is not a declared field (possible Deref or unresolved ownership)".into());
            }
            if !method
                .calls
                .iter()
                .all(|call| names.contains(call.as_str()))
            {
                self.reasons.insert(
                    "receiver call resolves outside the measured inherent-method group".into(),
                );
            }
        }
    }

    fn add_struct(&mut self, item: &syn::ItemStruct, conditional_parent: bool) {
        self.declaration_count += 1;
        self.fields
            .extend(item.fields.iter().enumerate().map(|(index, field)| {
                field
                    .ident
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| index.to_string())
            }));
        if conditional_parent
            || conditional(&item.attrs)
            || item.fields.iter().any(|field| conditional(&field.attrs))
        {
            self.reasons
                .insert("cfg-dependent declaration inventory is not compiler-selected".into());
        }
    }

    fn add_impl(&mut self, item: &syn::ItemImpl, conditional_parent: bool) {
        for member in &item.items {
            match member {
                syn::ImplItem::Fn(_) if item.trait_.is_some() => self.excluded_trait_methods += 1,
                syn::ImplItem::Fn(method) if method.sig.receiver().is_none() => {
                    self.excluded_static_methods += 1
                }
                syn::ImplItem::Fn(method) => self
                    .methods
                    .push(Method::collect(method, conditional_parent)),
                syn::ImplItem::Macro(_) => {
                    self.reasons
                        .insert("unexpanded impl macro may contain methods".into());
                }
                _ => {}
            }
        }
    }
}

impl Method {
    fn collect(method: &syn::ImplItemFn, conditional_parent: bool) -> Self {
        let mut observation = Self {
            name: method.sig.ident.to_string(),
            line: method.sig.ident.span().start().line,
            ..Default::default()
        };
        if conditional_parent || conditional(&method.attrs) {
            observation
                .reasons
                .insert("cfg-dependent methods are not compiler-selected".into());
        }
        observation.visit_block(&method.block);
        observation
    }
}

/// Whether macro input names the receiver: a `self` token, or `{self}` captured
/// by a format string.
const WHOLE_RECEIVER: &str =
    "whole receiver escape, alias, destructuring or indirect access is not resolved";

fn mentions_self(tokens: proc_macro2::TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(ident) => ident == "self",
        proc_macro2::TokenTree::Literal(literal) => captures_self(&literal.to_string()),
        proc_macro2::TokenTree::Group(group) => mentions_self(group.stream()),
        proc_macro2::TokenTree::Punct(_) => false,
    })
}

/// Standard and `anyhow` macros whose arguments are plain expressions.
fn expression_macro(path: &syn::Path) -> bool {
    let name = path
        .segments
        .last()
        .map(|segment| segment.ident.to_string());
    matches!(
        name.as_deref(),
        Some(
            "format"
                | "format_args"
                | "print"
                | "println"
                | "eprint"
                | "eprintln"
                | "write"
                | "writeln"
                | "panic"
                | "unreachable"
                | "assert"
                | "assert_eq"
                | "assert_ne"
                | "debug_assert"
                | "debug_assert_eq"
                | "debug_assert_ne"
                | "dbg"
                | "anyhow"
                | "bail"
                | "ensure"
        )
    )
}

fn captures_self(text: &str) -> bool {
    text.contains("{self}") || text.contains("{self:")
}

fn is_self(expression: &syn::Expr) -> bool {
    match expression {
        syn::Expr::Path(path) => path.qself.is_none() && path.path.is_ident("self"),
        syn::Expr::Paren(paren) => is_self(&paren.expr),
        syn::Expr::Group(group) => is_self(&group.expr),
        _ => false,
    }
}

impl<'ast> Visit<'ast> for Method {
    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        if is_self(&field.base) {
            self.fields.insert(match &field.member {
                syn::Member::Named(name) => name.to_string(),
                syn::Member::Unnamed(index) => index.index.to_string(),
            });
        } else {
            visit::visit_expr_field(self, field);
        }
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if is_self(&call.receiver) {
            self.calls.insert(call.method.to_string());
            for arg in &call.args {
                self.visit_expr(arg);
            }
        } else {
            visit::visit_expr_method_call(self, call);
        }
    }
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path.path.is_ident("self") {
            self.reasons.insert(WHOLE_RECEIVER.into());
        }
        visit::visit_expr_path(self, path);
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // `self` is hygienic: a macro reaches the receiver only through `self`
        // in its input. Formatting and assertion arguments are expressions,
        // read as written; any other macro given `self` is unknown.
        if !mentions_self(mac.tokens.clone()) {
            return;
        }
        let parser = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        match mac.parse_body_with(parser) {
            Ok(arguments) if expression_macro(&mac.path) => {
                arguments
                    .iter()
                    .for_each(|argument| self.visit_expr(argument));
            }
            _ => {
                self.reasons
                    .insert("macro body accesses are not expanded".into());
            }
        }
    }
    fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
        if captures_self(&literal.value()) {
            self.reasons.insert(WHOLE_RECEIVER.into());
        }
    }
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if conditional(std::slice::from_ref(attr)) {
            self.reasons
                .insert("cfg-dependent method body is not compiler-selected".into());
        }
    }
    // Nested items have their own receiver, not the enclosing method's state.
    fn visit_item(&mut self, _: &'ast syn::Item) {}
}

fn group_report(name: &str, group: &Methods) -> Group {
    let n = group.methods.len();
    let possible = n * n.saturating_sub(1) / 2;
    let (shared_pairs, adjacency) = method_graph(group);
    let components = components(&adjacency);
    let connected_pairs: usize = components
        .iter()
        .map(|component| component.len() * component.len().saturating_sub(1) / 2)
        .sum();
    let has_state = group.methods.iter().any(|method| !method.fields.is_empty());
    let applicable = possible > 0 && has_state;
    let complete = group.reasons.is_empty();
    let methods = method_rows(name, group, &components);
    let ratio = |pairs: usize| {
        (complete && applicable).then(|| round2(100.0 * pairs as f64 / possible as f64))
    };
    let row = TypeCohesion {
        path: String::new(),
        module_id: String::new(),
        package_name: String::new(),
        target_name: String::new(),
        qualified_type_name: name.into(),
        receiver_method_count: n,
        excluded_static_method_count: group.excluded_static_methods,
        excluded_trait_method_count: group.excluded_trait_methods,
        possible_method_pairs: possible,
        observed_shared_field_pairs: shared_pairs,
        observed_connected_method_pairs: connected_pairs,
        field_sharing_percent: ratio(shared_pairs),
        connected_pair_percent: ratio(connected_pairs),
        component_count: (complete && applicable).then_some(components.len()),
        applicable,
        not_applicable_reason: if possible == 0 {
            Some("fewer than two receiver methods".into())
        } else if !has_state {
            Some("no directly observed receiver state".into())
        } else {
            None
        },
        complete,
        limitations: join(&group.reasons, "; "),
    };
    (row, methods)
}

fn join(items: &BTreeSet<String>, separator: &str) -> String {
    items.iter().cloned().collect::<Vec<_>>().join(separator)
}

/// Pairs sharing a field, and the method graph: methods linked by a shared
/// field or a direct receiver call.
fn method_graph(group: &Methods) -> (usize, Vec<BTreeSet<usize>>) {
    let n = group.methods.len();
    let mut shared_pairs = 0usize;
    let mut adjacency = vec![BTreeSet::new(); n];
    for a in 0..n {
        for b in a + 1..n {
            let (left, right) = (&group.methods[a], &group.methods[b]);
            let shared = !left.fields.is_disjoint(&right.fields);
            shared_pairs += usize::from(shared);
            if shared || left.calls.contains(&right.name) || right.calls.contains(&left.name) {
                adjacency[a].insert(b);
                adjacency[b].insert(a);
            }
        }
    }
    (shared_pairs, adjacency)
}

/// One row per method, labelled with its connected component, in line order.
fn method_rows(name: &str, group: &Methods, components: &[Vec<usize>]) -> Vec<TypeCohesionMethod> {
    let mut methods = components
        .iter()
        .enumerate()
        .flat_map(|(component, indices)| {
            indices.iter().map(move |index| {
                let method = &group.methods[*index];
                TypeCohesionMethod {
                    path: String::new(),
                    qualified_type_name: name.into(),
                    name: method.name.clone(),
                    line: method.line,
                    component,
                    accessed_fields: join(&method.fields, ","),
                    receiver_calls: join(&method.calls, ","),
                    limitations: join(&method.reasons, "; "),
                }
            })
        })
        .collect::<Vec<_>>();
    methods.sort_by_key(|method| method.line);
    methods
}

fn components(adjacency: &[BTreeSet<usize>]) -> Vec<Vec<usize>> {
    let mut unseen: BTreeSet<_> = (0..adjacency.len()).collect();
    let mut groups = Vec::new();
    while let Some(start) = unseen.pop_first() {
        groups.push(component(adjacency, start, &mut unseen));
    }
    groups
}

/// The sorted members reachable from `start` among `unseen`, which loses them.
fn component(
    adjacency: &[BTreeSet<usize>],
    start: usize,
    unseen: &mut BTreeSet<usize>,
) -> Vec<usize> {
    let mut stack = vec![start];
    let mut group = Vec::new();
    while let Some(index) = stack.pop() {
        group.push(index);
        let reached = adjacency[index]
            .iter()
            .filter(|neighbor| unseen.remove(neighbor));
        stack.extend(reached);
    }
    group.sort();
    group
}

#[cfg(test)]
mod tests {
    use super::{Group, analyze};
    fn rows(source: &str) -> anyhow::Result<Vec<Group>> {
        Ok(analyze(&syn::parse_file(source)?, None).0)
    }
    #[test]
    fn incomplete_and_stateless_cohorts_abstain_from_ratios() -> anyhow::Result<()> {
        let (records, limitations) =
            analyze(&syn::parse_file("struct S; impl S { methods!(); }")?, None);
        assert!(records.is_empty());
        assert!(
            !limitations.is_empty(),
            "macro-only impls must not certify a complete empty result"
        );
        for body in [
            "let alias = self; alias.x",
            "unknown!(self.x)",
            "self.outside()",
            "format!(\"{self:?}\").len() as i32",
            "#[cfg(unix)] let x = self.x; x",
        ] {
            let source = format!(
                "struct S {{ x: i32 }} impl S {{ fn a(&self) -> i32 {{ {body} }} fn b(&self) -> i32 {{ self.x }} }}"
            );
            let records = rows(&source)?;
            assert!(!records[0].0.complete);
            assert!(records[0].0.field_sharing_percent.is_none());
        }
        // Formatting arguments are read; macros without `self` cannot reach
        // it; a nested item has its own receiver.
        for body in [
            "format!(\"{}\", self.x).len() as i32",
            "unknown!(1); self.x",
            "struct T; impl T { fn t(&self) { unknown!(self) } } self.x",
        ] {
            let source = format!(
                "struct S {{ x: i32 }} impl S {{ fn a(&self) -> i32 {{ {body} }} fn b(&self) -> i32 {{ self.x }} }}"
            );
            let records = rows(&source)?;
            assert_eq!(records[0].0.field_sharing_percent, Some(100.0), "{body}");
        }
        for source in [
            "struct S; impl S { fn a(&self) {} fn b(&self) {} }",
            "struct S(i32); impl S { fn a(&self) -> i32 { self.0 } }",
        ] {
            let records = rows(source)?;
            assert!(!records[0].0.applicable);
            assert!(records[0].0.component_count.is_none());
        }
        Ok(())
    }
    #[test]
    fn lexical_identity_multiple_impls_tuple_fields_and_cfg_are_preserved() -> anyhow::Result<()> {
        let records = rows("mod a { struct S(i32); impl S { fn a(&self) -> i32 { self.0 } }
            impl S { fn b(&self) -> i32 { self.0 } } }
            mod b { struct S(i32); #[cfg(unix)] impl S { fn a(&self) -> i32 { self.0 } fn b(&self) -> i32 { self.0 } } }")?;
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].0.qualified_type_name, "a::S");
        assert_eq!(records[0].0.field_sharing_percent, Some(100.0));
        assert!(!records[1].0.complete);
        assert!(records[1].0.field_sharing_percent.is_none());
        Ok(())
    }

    /// An item macro the fact helper left unexpanded may declare a struct
    /// or impl; one whose output it knows (no line recorded) does not.
    #[test]
    fn only_item_macros_the_helper_left_unexpanded_limit_cohesion() -> anyhow::Result<()> {
        let file = syn::parse_file("thread_local! { static D: u8 = 0; }\nmake!();\n")?;
        let unexpanded = std::collections::BTreeSet::from([2]);
        let (_, limitations) = analyze(&file, Some(&unexpanded));
        assert_eq!(limitations.len(), 1, "{limitations:?}");
        assert_eq!(analyze(&file, None).1.len(), 2, "nothing recorded");
        Ok(())
    }
}
