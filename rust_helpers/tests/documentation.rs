//! Authored documentation and comment-token regressions.
use rust_quality_lens_helpers::documentation::{Docs, Inventory};
use rust_quality_lens_helpers::safety_comments::Rationales;
use syn::visit::{self, Visit};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn crate_docs_use_ast_not_literal_text() -> Result {
    for source in [
        "//! Crate prose\npub fn f() {}",
        "/*! Crate prose */ pub fn f() {}",
        "#![doc = \"Crate prose\"] pub fn f() {}",
    ] {
        let inventory = Inventory::collect(&syn::parse_file(source)?);
        assert!(inventory.has_crate_docs, "{source}");
    }
    for source in [
        "//!\npub fn f() {}",
        "#![doc = \"  \"] pub fn f() {}",
        "const TEXT: &str = r#\"//! not docs\"#;",
        "#![doc(hidden)]\n//! Hidden prose\npub fn f() {}",
    ] {
        assert!(
            !Inventory::collect(&syn::parse_file(source)?).has_crate_docs,
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn item_aware_inventory_excludes_hidden_trees_and_trait_implementations() -> Result {
    let source = r#"
#[doc = ""] pub fn empty() {}
#[doc(hidden)] pub fn hidden() {}
pub struct S {
    /// Field contract.
    pub field: u8,
    private: u8,
}
impl S {
    /// Method contract.
    pub fn method() {}
    #[doc(hidden)] pub fn hidden() {}
    fn private() {}
}
pub enum E {
    /// Variant contract.
    A { /// Field contract.
        value: u8 },
    #[doc(hidden)] B { ignored: u8 },
    C(#[doc = "Tuple field contract."] u8),
}
pub trait T {
    /// Run contract.
    fn run();
    type Output;
    const N: u8;
    /// # Safety
    /// Caller must uphold the implementor's invariant.
    unsafe fn risk();
}
impl T for S {
    fn run() {}
    type Output = u8;
    const N: u8 = 0;
    unsafe fn risk() {}
}
#[doc(hidden)] pub mod hidden_parent {
    pub struct Inner { pub field: u8 }
    impl Inner { pub fn hidden() {} }
}
#[doc(hidden)] pub struct Hidden;
impl Hidden { pub fn hidden() {} }
impl hidden_parent::Inner { pub fn hidden_elsewhere() {} }
"#;
    let inventory = Inventory::collect(&syn::parse_file(source)?);
    assert_eq!(inventory.public_api_count, 14);
    assert_eq!(inventory.documented_public_api_count, 7);
    assert!(inventory.documentation_limitations.is_empty());
    Ok(())
}

#[test]
fn hidden_owner_names_do_not_hide_an_unrelated_inner_type() -> Result {
    let inventory = Inventory::collect(&syn::parse_file(
        "#[doc(hidden)] pub struct S; mod inner { pub struct S; impl S { pub fn visible() {} } } impl crate::S { pub fn hidden() {} }",
    )?);
    assert_eq!(inventory.public_api_count, 2);
    Ok(())
}

#[test]
fn nonliteral_conditional_and_generated_docs_are_unknown() -> Result {
    for source in [
        "#![doc = include_str!(\"crate.md\")]",
        "#[doc = include_str!(\"item.md\")] pub struct S;",
        "#[cfg_attr(feature = \"docs\", doc(hidden))] pub struct S;",
        "#[derive(Custom)] pub struct S;",
        "#[custom_attribute] pub fn f() {}",
        "make_public_items!();",
    ] {
        let inventory = Inventory::collect(&syn::parse_file(source)?);
        assert!(!inventory.documentation_limitations.is_empty(), "{source}");
    }
    let file = syn::parse_file("#![doc = include_str!(\"crate.md\")]")?;
    let inventory = Inventory::collect(&file);
    assert!(inventory.crate_documentation_unknown);
    assert!(!inventory.has_crate_docs);
    Ok(())
}

#[test]
fn safety_requires_a_real_heading_and_nonempty_section() -> Result {
    for source in [
        "/// # Safety\n/// Pointer must be valid.\npub unsafe fn f() {}",
        "#[doc = \"## Safety ##\\nPointer must be valid.\"] pub unsafe fn f() {}",
        "/// Safety\n/// ------\n/// Pointer must be valid.\npub unsafe fn f() {}",
        "/**\n * # Safety\n * Pointer must be valid.\n */ pub unsafe fn f() {}",
    ] {
        let file = syn::parse_file(source)?;
        let syn::Item::Fn(function) = &file.items[0] else {
            return Err("function expected".into());
        };
        assert!(
            Docs::from_attrs(&function.attrs).safety_section(),
            "{source}"
        );
    }
    for prose in [
        "The word safety is not a section.",
        "# Safety",
        "# Safety\n\n# Panics\nOther content.",
        "# Safety\n<!-- TODO -->",
        "```rust\n# Safety\nNot a heading.\n```",
        "    # Safety\n    Not a heading.",
        "# Safety notes\nNot the required heading.",
    ] {
        let source = format!("#[doc = {prose:?}] pub unsafe fn f() {{}}");
        let file = syn::parse_file(&source)?;
        let syn::Item::Fn(function) = &file.items[0] else {
            return Err("function expected".into());
        };
        assert!(
            !Docs::from_attrs(&function.attrs).safety_section(),
            "{prose}"
        );
    }
    Ok(())
}

#[derive(Default)]
struct UnsafeSpans(Vec<proc_macro2::Span>);
impl<'ast> Visit<'ast> for UnsafeSpans {
    fn visit_expr_unsafe(&mut self, expression: &'ast syn::ExprUnsafe) {
        self.0.push(expression.unsafe_token.span);
        visit::visit_expr_unsafe(self, expression);
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let Some(token) = item.unsafety {
            self.0.push(token.span);
        }
        visit::visit_item_impl(self, item);
    }
}

fn rationale(source: &str, expected: bool) -> Result {
    let file = syn::parse_file(source)?;
    let mut spans = UnsafeSpans::default();
    spans.visit_file(&file);
    assert!(!spans.0.is_empty());
    let comments = Rationales::new(source).ok_or("comment parser unavailable")?;
    for span in spans.0 {
        assert_eq!(comments.has_rationale(span), expected, "{source}");
    }
    Ok(())
}

#[test]
fn comment_groups_have_no_three_line_limit_and_support_block_comments() -> Result {
    rationale(
        "fn f() {\n// SAFETY: handles are valid,\n// uniquely owned,\n// remain open,\n// and the array lives through the call.\nlet result = unsafe { wait() };\n}",
        true,
    )?;
    let long = format!(
        "fn f() {{\n// SAFETY: caller invariant.\n{}unsafe {{ work() }};\n}}",
        "// Additional rationale.\n".repeat(40)
    );
    rationale(&long, true)?;
    rationale(
        "fn f() {\n/* SAFETY: caller guarantees validity.\n * All buffers remain allocated\n * through the operation. */\nunsafe { work() };\n}",
        true,
    )?;
    rationale(
        "fn f() {\n/* SAFETY: same-line caller invariant. */ unsafe { work() };\n}",
        true,
    )?;
    rationale(
        "// SAFETY: marker invariant holds for every implementation.\nunsafe impl Marker for S {}",
        true,
    )?;
    rationale(
        "fn f() {\nlet _é = 1;\n// SAFETY: unicode coordinates must still associate.\nlet é = unsafe { work() };\n}",
        true,
    )?;
    Ok(())
}

#[test]
fn wrapped_and_tail_expressions_inherit_the_containing_expression_rationale() -> Result {
    for expression in [
        "std::convert::identity(unsafe { *pointer })",
        "std::convert::identity(unsafe { *pointer });",
        "record_allocated_ptr(unsafe { System.alloc(layout) }, layout)",
        "record_allocated_ptr(unsafe { System.alloc_zeroed(layout) }, layout)",
        "(std::convert::identity(unsafe { *pointer }), 0)",
        "return std::convert::identity(unsafe { *pointer });",
    ] {
        rationale(
            &format!(
                "fn f() {{\n// SAFETY: the caller supplies valid inputs for this operation.\n{expression}\n}}"
            ),
            true,
        )?;
    }
    Ok(())
}

#[test]
fn containing_expressions_do_not_donate_unrelated_or_detached_comments() -> Result {
    for body in [
        "let text = \"SAFETY: not a comment\";\nstd::convert::identity(unsafe { *pointer })",
        "let text = r#\"// SAFETY: not a comment\"#;\nstd::convert::identity(unsafe { *pointer })",
        "// SAFETY: applies to an earlier statement.\nlet other = 0;\nstd::convert::identity(unsafe { *pointer })",
        "// SAFETY: detached.\n\nstd::convert::identity(unsafe { *pointer })",
        "// SAFETY: applies to an earlier statement.\nwork(); std::convert::identity(unsafe { *pointer })",
        "// SAFETY: a header cannot donate a rationale across a block boundary.\nif ready { std::convert::identity(unsafe { *pointer }) }",
        "// SAFETY: a header cannot donate a rationale across a block boundary.\nloop { std::convert::identity(unsafe { *pointer }); }",
    ] {
        rationale(&format!("fn f() {{\n{body}\n}}"), false)?;
    }
    Ok(())
}

#[test]
fn literals_empty_markers_and_unrelated_comments_are_not_rationales() -> Result {
    for body in [
        "let text = \"SAFETY: not a comment\";\nunsafe { work() };",
        "let text = r###\"\n// SAFETY: not a comment\n\"###;\nunsafe { work() };",
        "// SAFETY: belongs to a previous statement.\nlet other = 0;\nunsafe { work() };",
        "work(); // SAFETY: trailing comment on earlier code.\nunsafe { work() };",
        "// SAFETY: separated from operation.\n\nunsafe { work() };",
        "// SAFETY:\nunsafe { work() };",
        "/* SAFETY: */\nunsafe { work() };",
        "unsafe { work() };",
    ] {
        rationale(&format!("fn f() {{\n{body}\n}}"), false)?;
    }
    assert!(Rationales::new("fn broken( {").is_none());
    Ok(())
}
