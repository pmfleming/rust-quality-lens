//! Authored documentation and comment-token regressions.
use rust_quality_lens_helpers::documentation::{Docs, Inventory};
use rust_quality_lens_helpers::safety_comments::Rationales;
use syn::visit::{self, Visit};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn hidden_owner_names_do_not_hide_an_unrelated_inner_type() -> Result {
    let inventory = Inventory::collect(&syn::parse_file(
        "#[doc(hidden)] pub struct S; mod inner { pub struct S; impl S { pub fn visible() {} } } impl crate::S { pub fn hidden() {} }",
    )?);
    assert_eq!(inventory.public_api_count, 2);
    Ok(())
}

#[test]
fn a_thread_local_without_pub_declares_no_public_item() -> Result {
    let limits = |source: &str| -> std::result::Result<usize, syn::Error> {
        Ok(Inventory::collect(&syn::parse_file(source)?)
            .documentation_limitations
            .len())
    };
    assert_eq!(limits("thread_local! { static D: u8 = 0; }")?, 0);
    assert_eq!(limits("thread_local! { pub static D: u8 = 0; }")?, 1);
    assert_eq!(
        limits("criterion_group!(benches, run);")?,
        1,
        "a public function"
    );
    let shadowed = "macro_rules! thread_local { () => {} }\nthread_local! { static D: u8 = 0; }";
    assert_eq!(limits(shadowed)?, 1);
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

/// An `unsafe extern` block (required in Rust 2024, as in Windows FFI
/// declarations) leaves the file's comments readable: the comment parser
/// once rejected the whole file, so no rationale could be associated.
#[test]
fn unsafe_extern_blocks_leave_rationales_readable() -> Result {
    let block = "#[link(name = \"kernel32\")]\nunsafe extern \"system\" {\n    fn GetLastError() -> u32;\n}\n";
    let call = "unsafe { GetLastError() }";
    rationale(
        &format!(
            "{block}\nfn last() -> u32 {{\n    // SAFETY: GetLastError has no preconditions.\n    {call}\n}}\n"
        ),
        true,
    )?;
    rationale(
        &format!("{block}\nfn last() -> u32 {{\n    {call}\n}}\n"),
        false,
    )
}
