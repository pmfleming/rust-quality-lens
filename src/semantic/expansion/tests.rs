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

/// A not yet evaluated expansion of `macro_path` at `line` of `src/lib.rs`.
fn site(kind: MacroContext, macro_path: &str, line: usize) -> super::Expansion {
    let invocation = crate::facts::MacroInvocation {
        kind,
        macro_path: macro_path.into(),
        module_key: "lib".into(),
        line,
        column_utf16: 0,
    };
    let (path, package_name, syntax_target) = ("src/lib.rs".into(), "p".into(), "p".into());
    let source = super::SourceSite {
        path,
        package_name,
        syntax_target,
        invocation,
    };
    let unavailable = super::Status::Unavailable;
    super::Expansion::unavailable(source, unavailable, "expansion was not evaluated")
}

/// `kind name` of each declaration generated at an expanded `site`.
fn declared(site: &serde_json::Value) -> Vec<String> {
    let declarations = site["generated_syntax"]["declarations"].as_array();
    let text =
        |row: &serde_json::Value, key: &str| row[key].as_str().unwrap_or_default().to_string();
    let rows = declarations.into_iter().flatten();
    rows.map(|row| format!("{} {}", text(row, "kind"), text(row, "name")))
        .collect()
}

/// Each site's response must name the macro the site invokes and is parsed
/// in the site's context; after a transport failure no further site is asked.
#[cfg(unix)]
#[test]
fn responses_are_checked_parsed_in_context_and_stop_at_a_failure() -> Result<()> {
    let mut sites = [
        site(MacroContext::Item, "crate::make!", 1),
        site(MacroContext::Impl, "methods", 2),
        site(MacroContext::Item, "make", 3),
        site(MacroContext::Item, "make", 4),
        site(MacroContext::Item, "make", 5),
        site(MacroContext::Item, "make", 6),
    ];
    let item = "pub struct Made; pub enum Kind { A } pub fn made() {} pub trait Speak { fn speak(&self) {} }";
    let (mut client, script) = crate::semantic::lsp::tests::scripted_client()?;
    for (id, result) in [
        (1, json!({"name": "make", "expansion": item})),
        (
            2,
            json!({"name": "methods!", "expansion": "pub fn answer(&self) -> u8 { 42 }"}),
        ),
        (3, json!({"name": "other", "expansion": ""})),
        (4, json!({"name": "make"})),
    ] {
        script.send(Ok(json!({"id": id, "result": result})))?;
    }
    script.send(Err("transport closed".into()))?;
    let config = crate::config::LensConfig::test_config("expansion", std::path::Path::new("/p"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    super::query_sites(&config, &mut client, &mut sites, deadline);
    let sites = serde_json::to_value(&sites)?;
    assert_eq!(sites[0]["status"], "expanded");
    assert_eq!(sites[0]["backend_macro"], "make");
    let item = [
        "struct Made",
        "enum Kind",
        "function made",
        "trait-method speak",
    ];
    assert_eq!(declared(&sites[0]), item);
    assert_eq!(declared(&sites[1]), ["impl-method answer"]);
    for (site, reason) in [
        (2, "expansion name does not match the requested macro"),
        (3, "missing expansion text"),
        (4, "transport closed"),
        (5, "expansion was not evaluated"),
    ] {
        assert_eq!(sites[site]["status"], "unavailable", "{site}");
        assert_eq!(sites[site]["reason"], reason, "{site}");
    }
    Ok(())
}
