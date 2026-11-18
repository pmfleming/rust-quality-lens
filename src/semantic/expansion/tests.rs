use crate::facts::MacroContext;
use anyhow::Result;
use serde_json::json;

#[test]
fn generated_fragments_are_context_checked() -> Result<()> {
    for (kind, text, parsed) in [
        (MacroContext::Item, "", true),
        (MacroContext::Item, "struct Broken {", false),
        (MacroContext::Impl, "pub fn answer(&self) {}", true),
        (MacroContext::Impl, "struct NotAnImplItem;", false),
        (MacroContext::Impl, "} struct Escaped; impl Other {", false),
    ] {
        let syntax = serde_json::to_value(super::generated::parse(text, &kind))?;
        assert_eq!(syntax["parsed"], parsed);
        if !parsed {
            assert_eq!(syntax["declarations"], json!([]));
        }
    }
    let text = "/* é😀 */ struct Café { a: u8 }";
    let syntax = serde_json::to_value(super::generated::parse(text, &MacroContext::Item))?;
    assert_eq!(syntax["declarations"][0]["start_byte"], "/* é😀 */ ".len());
    assert_eq!(syntax["declarations"][0]["end_byte"], text.len());
    assert_eq!(syntax["declarations"][0]["observed_field_count"], 1);
    for text in [
        " ".repeat(65_537),
        format!("fn f() {{ {}0; }}", "return ".repeat(128)),
    ] {
        let syntax = serde_json::to_value(super::generated::parse(&text, &MacroContext::Item))?;
        assert_eq!(syntax["parsed"], false);
        assert_eq!(syntax["reason"], "fragment parser budget exceeded");
        assert_eq!(syntax["declarations"], json!([]));
    }
    Ok(())
}
