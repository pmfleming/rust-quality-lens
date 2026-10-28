//! Production authored documentation scope is separate from diagnostic counts.
use rust_quality_lens_helpers::documentation::{Inventory, test_only};

#[test]
fn test_only_items_and_unknown_test_macros_do_not_pollute_production_obligations()
-> Result<(), Box<dyn std::error::Error>> {
    let file = syn::parse_file(
        "/// Record.\npub struct S; #[cfg(test)] mod checks { pub struct Missing; generated_test_api!(); } pub trait T { #[cfg(test)] fn support(); /// API.\nfn api(); }",
    )?;
    let inventory = Inventory::collect(&file);
    assert_eq!(inventory.public_api_count, 5);
    assert_eq!(inventory.documented_public_api_count, 2);
    assert_eq!(inventory.production_public_api_count, 3);
    assert_eq!(inventory.production_documented_public_api_count, 2);
    assert!(!inventory.documentation_limitations.is_empty());
    assert!(inventory.production_documentation_limitations.is_empty());
    Ok(())
}

#[test]
fn public_scope_records_support_compiler_checked_debug() {
    fn requires_debug<T: std::fmt::Debug>() {}
    requires_debug::<rust_quality_lens_helpers::lexical::ScopeRecord>();
}

#[test]
fn cfg_test_classification_does_not_exclude_possible_production_branches()
-> Result<(), Box<dyn std::error::Error>> {
    for (attribute, expected) in [
        ("#[cfg(test)]", true),
        ("#[cfg(all(unix, test))]", true),
        ("#[cfg(any(test, all(test, unix)))]", true),
        ("#[cfg(any(test, unix))]", false),
        ("#[cfg(not(test))]", false),
        ("#[unknown_producer::test]", false),
        ("#[cfg_attr(test, allow(dead_code))]", false),
    ] {
        let file = syn::parse_file(&format!("{attribute} pub fn f() {{}}"))?;
        let syn::Item::Fn(function) = &file.items[0] else {
            return Err("function expected".into());
        };
        assert_eq!(test_only(&function.attrs), expected, "{attribute}");
    }
    Ok(())
}
