//! Which unexpanded macros and attributes can change a syntax inventory.
//!
//! A syntax extractor cannot expand macros, so anything that might generate
//! items must make evidence partial. Most invocations in real code cannot:
//! standard formatting and assertion macros, and derives whose only output is
//! an implementation of the named trait. Treating those as unknown made every
//! ordinary project partial and the signal meaningless. Anything not listed
//! here, or shadowed by a local `macro_rules!` of the same name, stays unknown.

/// Last path segment and, when qualified, the first one (`std`, `anyhow`...).
fn split(path: &str) -> (Option<&str>, &str) {
    let mut segments = path.trim_start_matches("::").split("::");
    let first = segments.next().unwrap_or_default();
    match segments.last() {
        Some(last) => (Some(first), last),
        None => (None, first),
    }
}

/// Macros whose expansion generates no items: std/core formatting, assertions,
/// literals and compile-time queries, plus `anyhow` and `serde_json::json`.
#[must_use]
pub fn generates_no_items(path: &str) -> bool {
    let (crate_name, name) = split(path);
    let standard = matches!(
        name,
        "format"
            | "format_args"
            | "print"
            | "println"
            | "eprint"
            | "eprintln"
            | "write"
            | "writeln"
            | "panic"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "unreachable"
            | "unimplemented"
            | "todo"
            | "vec"
            | "matches"
            | "dbg"
            | "concat"
            | "stringify"
            | "line"
            | "column"
            | "file"
            | "module_path"
            | "cfg"
            | "env"
            | "option_env"
            | "include_str"
            | "include_bytes"
            | "compile_error"
    ) && crate_name.is_none_or(|krate| matches!(krate, "std" | "core" | "alloc"));
    let dependency = match crate_name {
        None => matches!(name, "anyhow" | "bail" | "ensure" | "json"),
        Some("anyhow") => matches!(name, "anyhow" | "bail" | "ensure"),
        Some("serde_json") => name == "json",
        // Token-stream and type-path builders, never items.
        Some("syn") => matches!(name, "Token" | "parse_quote" | "parse_macro_input"),
        Some("quote") => matches!(name, "quote" | "quote_spanned" | "format_ident"),
        Some(_) => false,
    };
    standard || dependency
}

/// Derives that only implement the named trait for the annotated item.
#[must_use]
pub fn trait_only_derive(path: &str) -> bool {
    let (_, name) = split(path);
    matches!(
        name,
        "Debug"
            | "Clone"
            | "Copy"
            | "PartialEq"
            | "Eq"
            | "PartialOrd"
            | "Ord"
            | "Hash"
            | "Default"
            | "Serialize"
            | "Deserialize"
            | "Parser"
            | "Args"
            | "Subcommand"
            | "ValueEnum"
            | "Error"
    )
}

/// Attributes with no item output: helper attributes consumed by the
/// derives above, and test-harness markers.
#[must_use]
pub fn inert_helper(name: &str) -> bool {
    matches!(
        name,
        "serde"
            | "arg"
            | "command"
            | "value"
            | "clap"
            | "group"
            | "default"
            | "error"
            | "from"
            | "source"
            | "test"
            | "ignore"
            | "should_panic"
    )
}

/// Whether `#[derive(...)]` names only trait-only derives.
#[must_use]
pub fn known_derive(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("derive")
        && attr
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .is_ok_and(|paths| {
                paths.iter().all(|path| {
                    trait_only_derive(
                        &path
                            .segments
                            .last()
                            .map_or_else(String::new, |s| s.ident.to_string()),
                    )
                })
            })
}

/// `#[cfg(test)]` exactly: the test build, which the inventory already scopes.
#[must_use]
pub fn test_cfg(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("cfg")
        && attr
            .parse_args::<syn::Ident>()
            .is_ok_and(|ident| ident == "test")
}

/// Names this file defines with `macro_rules!` items, which shadow trusted
/// names. Taken from syntax, so macro text inside strings does not count.
#[must_use]
pub fn local_macro_names(file: &syn::File) -> std::collections::HashSet<String> {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Definitions(std::collections::HashSet<String>);
    impl<'ast> Visit<'ast> for Definitions {
        fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
            if item.mac.path.is_ident("macro_rules")
                && let Some(name) = &item.ident
            {
                self.0.insert(name.to_string());
            }
        }
    }
    let mut definitions = Definitions::default();
    definitions.visit_file(file);
    definitions.0
}

/// A trusted macro (see [`generates_no_items`]) not shadowed locally.
#[must_use]
pub fn trusted_macro(path: &str, local: &std::collections::HashSet<String>) -> bool {
    generates_no_items(path) && !local.contains(split(path).1)
}

#[cfg(test)]
mod tests {
    use super::{generates_no_items, known_derive, test_cfg, trait_only_derive};

    #[test]
    fn only_listed_macros_and_derives_are_trusted() {
        for trusted in [
            "format",
            "std::format",
            "assert_eq",
            "anyhow::bail",
            "serde_json::json",
            "vec",
        ] {
            assert!(generates_no_items(trusted), "{trusted}");
        }
        for unknown in [
            "make",
            "lazy_static",
            "other::format",
            "thread_local",
            "quote::unknown",
        ] {
            assert!(!generates_no_items(unknown), "{unknown}");
        }
        assert!(trait_only_derive("serde::Serialize"));
        assert!(!trait_only_derive("Builder"));
        let derive: syn::Attribute = syn::parse_quote!(#[derive(Debug, Clone, serde::Serialize)]);
        assert!(known_derive(&derive));
        let custom: syn::Attribute = syn::parse_quote!(#[derive(Debug, Builder)]);
        assert!(!known_derive(&custom));
        assert!(test_cfg(&syn::parse_quote!(#[cfg(test)])));
        assert!(!test_cfg(&syn::parse_quote!(#[cfg(unix)])));
    }
}
