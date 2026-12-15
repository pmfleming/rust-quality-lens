//! Path, attribute and module-file helpers shared by the visitors.
use super::{DependencyReferenceFact, FactVisitor, FileFacts, LocationFact};
use proc_macro2::Span;
use quote::ToTokens;
use rust_quality_lens_helpers::normalize_path;
use std::collections::BTreeMap;
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{Attribute, Item, ReturnType, Type, UseTree};

pub(super) fn failed_record(path: &str, parse_status: String) -> FileFacts {
    let mut facts = FactVisitor::new(path, "").into_facts_with_status(parse_status);
    facts.syntax_backend = "none".to_string();
    facts.source_metrics_available = false;
    facts
}

pub(super) fn target_kind_for_path(path: &str) -> &'static str {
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

pub(super) fn entrypoint_kind_for_path(path: &str) -> Option<&'static str> {
    match target_kind_for_path(path) {
        "bin" => Some("bin"),
        "test" => Some("test"),
        "bench" => Some("bench"),
        "example" => Some("example"),
        _ => None,
    }
}

pub(super) fn collect_use_tree(
    prefix: (&str, Option<Span>),
    tree: &UseTree,
    dependencies: &mut Vec<String>,
    dependency_references: &mut Vec<DependencyReferenceFact>,
    escape_counts: &mut BTreeMap<String, usize>,
    escape_locations: &mut Vec<LocationFact>,
) {
    let (prefix, prefix_span) = prefix;
    match tree {
        // Only what a tree imports is a dependency. The modules its path
        // passes through are not: `use crate::schema::{Row}` depends on the
        // module defining `Row`, not also on a `schema` that re-exports it.
        UseTree::Path(path) => {
            let next = join_path(prefix, &path.ident.to_string());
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

pub(super) fn push_dependency_reference(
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

pub(super) fn join_path(prefix: &str, next: &str) -> String {
    if prefix.is_empty() {
        next.to_string()
    } else {
        format!("{prefix}::{next}")
    }
}

pub(super) fn child_module_key(parent: &str, child: &str) -> String {
    if parent == "lib" || parent == "main" || parent.is_empty() {
        child.to_string()
    } else {
        format!("{parent}::{child}")
    }
}

pub(super) fn module_file_path(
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

pub(super) fn path_attr_value(attrs: &[Attribute]) -> Option<String> {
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

pub(super) fn impl_type_path(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => Some(path_to_string(&path.path)),
        Type::Reference(reference) => impl_type_path(&reference.elem),
        _ => None,
    }
}

pub(super) fn type_dependency_string(ty: &Type) -> Option<String> {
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

pub(super) fn returns_container_ref(output: &ReturnType) -> bool {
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

/// Whether a function body declares an item a `#[cfg]` could add to or remove
/// from the type inventory: anything but nested functions, imports and values.
pub(super) fn declares_types(block: &syn::Block) -> bool {
    struct Finder(bool);
    impl<'ast> Visit<'ast> for Finder {
        fn visit_item(&mut self, item: &'ast Item) {
            self.0 |= !matches!(
                item,
                Item::Fn(_) | Item::Use(_) | Item::Const(_) | Item::Static(_)
            );
            visit::visit_item(self, item);
        }
    }
    let mut finder = Finder(false);
    finder.visit_block(block);
    finder.0
}

pub(super) fn is_public(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
}

pub(super) fn has_test_attrs(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let path = path_to_string(attr.path());
        is_test_attribute(&path)
            || (path == "cfg" && attr.meta.to_token_stream().to_string().contains("test"))
    })
}

/// Whether attributes make their item compile only in test builds: a
/// test-function attribute, or a `#[cfg]` that requires `test`. Anything that
/// can compile without `test`, such as `#[cfg(any(test, feature = "x"))]` or
/// `#[cfg(not(test))]`, is not test-only.
pub(super) fn test_only_attrs(attrs: &[Attribute]) -> bool {
    rust_quality_lens_helpers::documentation::test_only(attrs)
        || attrs
            .iter()
            .any(|attr| is_test_attribute(&path_to_string(attr.path())))
}

/// The outer attributes of an item.
pub(super) fn item_attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

pub(super) fn is_test_attribute(path: &str) -> bool {
    let tail = path.rsplit("::").next().unwrap_or(path);
    matches!(
        tail,
        "test" | "rstest" | "test_case" | "wasm_bindgen_test" | "quickcheck"
    ) || path.ends_with("::test")
        || path.ends_with("::rstest")
        || path.ends_with("::test_case")
}

pub(super) fn is_test_generating_macro(path: &str) -> bool {
    let tail = path.rsplit("::").next().unwrap_or(path);
    matches!(
        tail,
        "proptest" | "quickcheck" | "parameterized" | "rstest_reuse" | "test_suite" | "test_matrix"
    )
}

pub(super) fn is_linkage_attribute(path: &str, tokens: &str) -> bool {
    matches!(
        path,
        "no_mangle" | "export_name" | "link_name" | "link_section" | "used"
    ) || (path == "unsafe"
        && ["no_mangle", "export_name", "link_name", "link_section"]
            .iter()
            .any(|name| tokens.contains(name)))
}

pub(super) fn is_raw_memory_api(name: &str) -> bool {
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

pub(super) fn path_to_string(path: &syn::Path) -> String {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

pub(super) fn path_ends_with(path: &syn::Path, tail: &str) -> bool {
    path.segments
        .last()
        .map(|segment| segment.ident == tail)
        .unwrap_or(false)
}

pub(super) fn span_start_line(span: Span) -> usize {
    span.start().line
}

pub(super) fn span_line_span(span: Span) -> usize {
    let start = span.start().line;
    let end = span.end().line;
    end.saturating_sub(start) + 1
}
