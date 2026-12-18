use super::FactVisitor;
use super::fallback::tree_sitter_fallback;
use syn::visit::Visit;

fn facts(source: &str) -> super::FileFacts {
    let Ok(file) = syn::parse_file(source) else {
        panic!("test source should parse");
    };
    let mut visitor = FactVisitor::new("src/lib.rs", source);
    visitor.visit_file(&file);
    visitor.into_facts()
}

#[test]
fn ordinary_derives_and_formatting_keep_the_type_inventory_complete() {
    let ordinary = facts(
        "#[derive(Debug, Clone, serde::Serialize)]\n#[serde(rename_all = \"snake_case\")]\npub struct A { x: u8 }\nfn f() -> String { format!(\"{}\", vec![1].len()) }\n#[cfg(test)]\nmod tests { #[test] fn t() { assert_eq!(1, 1); } }\n// Text is not a definition:\nconst NOTE: &str = \"macro_rules! format { () => {} }\";\n#[cfg(unix)]\nfn platform() { #[cfg(windows)] let _x = 1; }\n",
    );
    assert!(
        ordinary.type_identity_limitations.is_empty(),
        "{:?}",
        ordinary.type_identity_limitations
    );
    let opaque = facts(
        "#[derive(Builder)] struct B;\nmake!();\nmacro_rules! format { () => {} }\nfn g() { format!(); }\n#[cfg(unix)] fn h() { struct Local; }\n",
    );
    let limits = opaque.type_identity_limitations.join("\n");
    for expected in ["#[derive]", "make!", "format!", "#[cfg]"] {
        assert!(limits.contains(expected), "{expected}: {limits}");
    }
}

#[test]
fn macro_sites_keep_context_and_utf16_invocation_positions() {
    let conditional = facts("cfg_select! { unix => { mod unix; } _ => { mod fallback; } }");
    assert!(
        conditional
            .unsupported_patterns
            .iter()
            .any(|pattern| pattern.contains("cfg_select!"))
    );
    let parsed = facts(
        "macro_rules! make { () => {} }\n/* é😀 */ make!();\nstruct Owner; impl Owner { make!(); }\n",
    );
    assert_eq!(parsed.macro_invocations.len(), 2);
    let item = &parsed.macro_invocations[0];
    assert_eq!(item.kind, "item");
    assert_eq!(item.macro_path, "make");
    assert_eq!(item.line, 2);
    assert_eq!(item.column_utf16, "/* é😀 */ ".encode_utf16().count());
    assert_eq!(parsed.macro_invocations[1].kind, "impl");
}

/// `thread_local!`, `compile_error!` and Criterion's group and main macros
/// leave no gap; the same names defined by the file, and unknown item
/// macros, still do.
#[test]
fn item_macros_with_a_known_output_leave_no_gap() {
    let gaps = |source: &str| {
        let facts = facts(source);
        let mut gaps = facts.unsupported_patterns;
        gaps.extend(facts.type_identity_limitations);
        (gaps, facts.macro_invocations.len())
    };
    let known = "thread_local! { static DEPTH: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }\n\
                 compile_error!(\"unsupported\");\n\
                 criterion::criterion_group!(benches, run);\ncriterion_main!(benches);\nfn run() {}\n";
    assert_eq!(gaps(known), (Vec::new(), 0));
    let shadowed = "macro_rules! thread_local { () => { pub fn made() {} } }\nthread_local!();\nlazy_static! {}\n";
    let (shadowed, invocations) = gaps(shadowed);
    assert_eq!(invocations, 2, "{shadowed:?}");
    for expected in [
        "unexpanded item macro thread_local!",
        "unexpanded item macro lazy_static!",
        "unexpanded macro thread_local! may generate types",
    ] {
        assert!(
            shadowed.iter().any(|gap| gap.contains(expected)),
            "{expected}: {shadowed:?}"
        );
    }
}

#[test]
fn local_identifiers_do_not_become_module_dependencies() {
    let facts = facts(
        r#"
mod service;
use crate::schema::{Row, nested::Other};
fn local() {
let service = 1;
let _ = service;
crate::service::run();
}
"#,
    );
    // Imported names are dependencies; the modules on their path are not.
    assert_eq!(
        facts.dependencies,
        [
            "crate::schema::Row",
            "crate::schema::nested::Other",
            "crate::service::run"
        ]
    );
}

#[test]
fn imported_names_keep_the_full_path_they_import() {
    let facts = facts(
        "use super::{flow, Pair as P, nested::{self}, other::{self as alias}};\nuse std::collections::*;\nfn f() { mod inner { use crate::deep::Thing; } }\n",
    );
    let imported = facts
        .imported_names
        .iter()
        .map(|import| (import.name.as_str(), import.path.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        imported,
        [
            ("P", "super::Pair"),
            ("Thing", "crate::deep::Thing"),
            ("alias", "super::other"),
            ("flow", "super::flow"),
            ("nested", "super::nested"),
        ]
    );
}

/// `super::` in an inline module is relative to it, and a name a `use`
/// binds there is bound there, so each reference and each imported name
/// says which inline module it is written in.
#[test]
fn references_and_imports_name_the_inline_module_they_are_written_in() {
    let facts = facts(
        "use super::Top;\nmod tests {\n    use super::*;\n    use crate::tool::Tool;\n    mod deeper { fn f() { super::super::up(); } }\n    fn g() { vec![super::Top] }\n}\n",
    );
    let found = facts
        .dependency_references
        .iter()
        .map(|reference| {
            (
                reference.raw_path.as_str(),
                reference.inline_module.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            ("crate::tool::Tool", "tests"),
            ("super::*", "tests"),
            ("super::Top", ""),
            ("super::Top", "tests"),
            ("super::super::up", "tests::deeper"),
            ("vec", "tests"),
        ]
    );
    let imported = facts
        .imported_names
        .iter()
        .map(|import| (import.name.as_str(), import.inline_module.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(imported, [("Tool", "tests"), ("Top", "")]);
}

#[test]
fn paths_in_expression_macro_arguments_are_references_at_their_last_segment() {
    let source = "fn f() {\n    let v = vec![slow::check(), crate::fast::run(x)];\n    assert_eq!(format!(\"{}\", a::B), <T as c::Trait>::NAME);\n    json!({\"k\": d::e()});\n}\n";
    let facts = facts(source);
    let found = facts
        .dependency_references
        .iter()
        .map(|reference| {
            let line = source.lines().nth(reference.line - 1).unwrap_or_default();
            let token = line[reference.column..]
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or_default();
            (reference.raw_path.as_str(), token)
        })
        .collect::<Vec<_>>();
    for expected in [
        ("slow::check", "check"),
        ("crate::fast::run", "run"),
        ("a::B", "B"),
        ("c::Trait::NAME", "NAME"),
        ("format", "format"),
        ("vec", "vec"),
    ] {
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    // A `json!` object is not a list of expressions.
    assert!(!found.iter().any(|(path, _)| path.starts_with("d::")));
}

#[test]
fn method_calls_and_named_field_accesses_are_recorded_at_their_name() {
    fn at<'a>(source: &str, sites: &'a [super::NamedSite]) -> Vec<(&'a str, bool)> {
        sites
            .iter()
            .map(|site| {
                let line = source.lines().nth(site.line - 1).unwrap_or_default();
                (
                    site.name.as_str(),
                    line[site.column..].starts_with(&site.name),
                )
            })
            .collect::<Vec<_>>()
    }
    let source = "struct Config { root: u8 }\nenum Shape { Round { radius: u8 }, Flat(u8) }\ntrait Fingerprint { fn digest(&self) -> u8; }\nimpl Config { fn input(&self) -> u8 { self.root } }\nfn f(c: Config, pair: (u8, u8)) {\n    let _ = c.input() + pair.0 + c.root;\n    assert_eq!(c.input(), vec![c.root].len() as u8);\n}\n";
    let facts = facts(source);
    assert_eq!(
        at(source, &facts.method_calls),
        [("input", true), ("input", true), ("len", true)]
    );
    assert_eq!(
        at(source, &facts.field_accesses),
        [("root", true), ("root", true), ("root", true)]
    );
    assert_eq!(facts.declared_methods, ["digest", "input"]);
    assert_eq!(facts.declared_fields, ["radius", "root"]);
}

/// A crab is one character and two UTF-16 units; `é` is one of each. Paths,
/// imports, method calls and field accesses after them are positioned in
/// UTF-16 units, as the resolver counts.
#[test]
fn reference_columns_count_utf16_units() {
    let source = "use crate::a::B;\nfn f(c: C) -> u8 {\n    let _ = \"é🦀🦀\"; crate::a::run(c.input(), c.root)\n}\n";
    let facts = facts(source);
    let units = |prefix: &str| prefix.encode_utf16().count();
    let line = "    let _ = \"é🦀🦀\"; crate::a::run(c.input(), c.root)";
    let column = |name: &str| units(&line[..line.find(name).unwrap_or_default()]);
    let reference = |raw: &str| {
        let found = facts.dependency_references.iter();
        let mut found = found.filter(|reference| reference.raw_path == raw);
        found
            .next()
            .map(|reference| (reference.line, reference.column))
    };
    assert_eq!(reference("crate::a::B"), Some((1, 14)));
    assert_eq!(reference("crate::a::run"), Some((3, column("run("))));
    // Bytes less one for `é` and two for each crab.
    assert_eq!(column("run("), line.find("run(").unwrap_or_default() - 5);
    let calls = &facts.method_calls;
    assert_eq!((calls[0].line, calls[0].column), (3, column("input")));
    let fields = &facts.field_accesses;
    assert_eq!((fields[0].line, fields[0].column), (3, column("root")));
}

#[test]
fn glob_navigation_points_to_the_module_but_escape_evidence_points_to_the_star() {
    let source = "use self::__interfaces::*;\nuse crate::protocol::{\n    *, nested::{*}\n};\n";
    let facts = facts(source);
    let globs = facts
        .dependency_references
        .iter()
        .filter(|reference| reference.raw_path.ends_with("::*"))
        .collect::<Vec<_>>();
    assert_eq!(globs.len(), 3);
    for (reference, token) in globs.iter().zip(["protocol", "nested", "__interfaces"]) {
        let Some(line) = source.lines().nth(reference.line - 1) else {
            panic!("glob reference must point into the fixture");
        };
        assert!(
            line[reference.column..].starts_with(token),
            "{}",
            reference.raw_path
        );
    }
    let lines = facts
        .escape_locations
        .iter()
        .filter(|location| location.kind == "glob_import")
        .map(|location| location.line)
        .collect::<Vec<_>>();
    assert_eq!(lines, [1, 3, 3]); // every glob retains its own escape evidence
}

#[test]
fn public_reexports_contribute_to_api_surface() {
    let undocumented = facts("pub use crate::service::run;");
    assert_eq!(undocumented.public_api_count, 1);
    assert_eq!(undocumented.documentation_documented_public_api_count, 0);

    let documented = facts("/// Runs the service.\npub use crate::service::run;");
    assert_eq!(documented.documentation_documented_public_api_count, 1);
}

#[test]
fn tree_sitter_standard_metrics_match_syn_on_valid_rust() {
    for (name, cognitive, source) in [
        (
            "nested",
            7,
            r#"
fn nested(left: bool, right: bool) {
if left && right {
    while left {
        if right { break; }
    }
}
}
"#,
        ),
        (
            "guarded",
            3,
            r#"
fn guarded(input: Option<i32>, limit: Result<i32, ()>) -> i32 {
match input {
    Some(value) if let Ok(max) = limit && value < max => value,
    _ => 0,
}
}
"#,
        ),
    ] {
        let syn_facts = facts(source);
        let tree_sitter_facts = tree_sitter_fallback("src/lib.rs", source, "forced fallback");
        let Some(syn_function) = syn_facts.functions.first() else {
            panic!("syn function should exist");
        };
        let Some(tree_sitter_function) = tree_sitter_facts.functions.first() else {
            panic!("tree-sitter function should exist");
        };

        assert_eq!(syn_function.name, name);
        assert_eq!(syn_function.cyclomatic_complexity, 5, "{name}");
        assert_eq!(syn_function.cognitive_complexity, cognitive, "{name}");
        if name == "nested" {
            assert_eq!(tree_sitter_facts.syntax_error_count, 0);
            assert_eq!(syn_function.max_nesting_depth, 3);
            assert!(syn_function.branch_pressure >= 6);
            assert!(syn_function.path_pressure >= 4);
        }
        assert_eq!(
            tree_sitter_function.cyclomatic_complexity,
            syn_function.cyclomatic_complexity
        );
        assert_eq!(
            tree_sitter_function.cognitive_complexity,
            syn_function.cognitive_complexity
        );
    }
}

/// An `else if` continues its chain: each arm adds a branch and a path (to
/// the function's own one) at
/// the depth of the first `if`, never a nesting level, and an `if` inside an
/// arm nests one level below the chain.
#[test]
fn else_if_chains_branch_without_nesting() {
    let pressures = |source: &str| {
        let syn_facts = facts(source);
        let Some(function) = syn_facts.functions.first() else {
            panic!("the function should exist");
        };
        (
            function.branch_pressure,
            function.path_pressure,
            function.max_nesting_depth,
        )
    };
    let chain = "fn chain(n: u8) -> u8 {\n    if n == 0 { 0 } else if n == 1 { 1 } else if n == 2 { 2 } \
                 else if n == 3 { 3 } else { 4 }\n}\n";
    assert_eq!(pressures(chain), (4, 5, 1), "four arms at depth zero");
    let nested = "fn nested(n: u8, m: bool) -> u8 {\n    if n == 0 { 0 } else if m { if n == 1 { 1 } else { 2 } } \
                  else { 3 }\n}\n";
    assert_eq!(pressures(nested), (4, 4, 2), "the inner if nests once");
    let in_else = "fn in_else(n: u8, m: bool) -> u8 {\n    if n == 0 { 0 } else { if m { 1 } else { 2 } }\n}\n";
    assert_eq!(pressures(in_else), (3, 3, 2), "an if in a plain else nests");
}

/// Items only test builds compile are test-only spans; anything a build
/// without `test` can compile is not.
#[test]
fn test_only_items_are_recorded_as_line_spans() {
    let source = "fn project() {}\n#[test]\nfn unit() {}\n#[cfg(test)]\nmod tests {\n    fn helper() {}\n    #[test] fn inner() {}\n}\n#[cfg(any(test, feature = \"x\"))]\nfn shared() {}\n#[cfg(not(test))]\nfn production() {}\nstruct S;\nimpl S {\n    #[cfg(test)]\n    fn fixture() {}\n    fn method() {}\n}\n#[cfg(all(test, unix))]\nfn unix_helper() {}\n#[tokio::test]\nasync fn asynchronous() {}\n";
    let parsed = facts(source);
    let spans = parsed
        .test_only_spans
        .iter()
        .map(|span| (span.start_line, span.end_line))
        .collect::<Vec<_>>();
    assert_eq!(spans, [(2, 3), (4, 8), (15, 16), (19, 20), (21, 22)]);
    assert!(!parsed.test_only_file);
    assert_eq!(parsed.test_only_nonblank_line_count, 13);
    let whole = facts("#![cfg(test)]\nfn helper() {}\n");
    assert!(whole.test_only_file);
    assert!(!facts("#![cfg(any(test, doc))]\nfn helper() {}\n").test_only_file);
}

/// An item declared in a function body is measured on its own, by syn and
/// tree-sitter alike: its branches and lines are not the function's, except
/// a line it shares with the function's own code. Closures stay with it.
#[test]
fn items_declared_in_a_function_belong_to_themselves() {
    let source = "fn outer(flag: bool) -> u8 {\n    fn helper(flag: bool) -> u8 {\n        if flag { 1 } else { 0 }\n    }\n    const LIMIT: u8 = if cfg!(unix) { 3 } else { 4 }; let pick = |v: u8| if v > LIMIT { v } else { 0 };\n    pick(helper(flag))\n}\n#[test]\nfn checks() {\n    fn helper(value: u8) { assert_eq!(value, 1); }\n    let check = |value: u8| assert!(value > 0);\n    helper(1);\n    check(1);\n}\n";
    let syn_facts = facts(source);
    let tree_sitter_facts = tree_sitter_fallback("src/lib.rs", source, "forced fallback");
    for functions in [&syn_facts.functions, &tree_sitter_facts.functions] {
        let measures = functions
            .iter()
            .map(|function| {
                let nested = function.nested_item_lines.iter();
                let nested = nested.map(|span| (span.start_line, span.end_line));
                (
                    function.name.as_str(),
                    function.source_line_count,
                    nested.collect::<Vec<_>>(),
                    function.cyclomatic_complexity,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            measures,
            [
                ("outer", 4, vec![(2, 4)], 2),
                ("helper", 3, vec![], 2),
                ("checks", 5, vec![(10, 10)], 1),
                ("helper", 1, vec![], 1),
            ]
        );
    }
    let [test] = syn_facts.tests.as_slice() else {
        panic!("one test: {}", syn_facts.tests.len());
    };
    // The nested helper's assertion is its own; the closure's is the test's.
    assert_eq!((test.assertion_count, test.sut_call_count), (1, 2));
}

/// A body's checks, and the calls test-quality may resolve to helpers: a bare
/// name through the file's imports, a qualifier through an imported module.
/// Method calls, calls of a parameter or of a closure bound with `let`, names
/// two imports bind differently and a nested function's body are not the
/// body's; a function with checks of its own records no calls.
#[test]
fn bodies_record_their_checks_and_the_calls_that_may_reach_helpers() {
    let source = "use support::{verify, inspect as look};\nuse std::mem;\nuse crate::a::clash;\nmod m { use crate::b::clash; }\n#[test]\nfn t(given: u8) -> Result<(), String> {\n    fn nested() { assert!(true); other(); }\n    let local = |v: u8| v;\n    verify(1); look(2); mem::swap(&mut 1, &mut 2); checks::verify(3); local(4); given(5); clash(); bare(); bare(); Vec::<u8>::new(); value.push(6); assert_close(1.0, 1.0);\n    anyhow::ensure!(true); ensure_eq!(1, 1); bail!(\"no\");\n    Ok(())\n}\nfn helper() -> u8 { assert_eq!(1, 1); other() }\nfn plain() { other(); other(); }\n";
    let facts = facts(source);
    let [test] = facts.tests.as_slice() else {
        panic!("one test: {}", facts.tests.len());
    };
    assert_eq!(test.assertion_count, 3);
    assert_eq!(
        test.calls,
        [
            "support::verify",
            "support::inspect",
            "mem::swap",
            "checks::verify",
            "bare",
            "bare",
            "Vec::new",
            "Ok"
        ]
    );
    let functions = facts
        .functions
        .iter()
        .map(|function| {
            let calls = function.calls.iter().map(String::as_str);
            (
                function.name.as_str(),
                function.check_count,
                calls.collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        functions,
        [
            ("t", 3, vec![]),
            ("nested", 1, vec![]),
            ("helper", 1, vec![]),
            ("plain", 0, vec!["other"]),
        ]
    );
}

/// Each reference and module declaration carries the `cfg` conditions of
/// the code it is in, as written; `cfg_attr` applying `cfg` is conditional
/// on its own predicate too, and `cfg!` makes nothing conditional.
#[test]
fn references_and_module_declarations_carry_their_cfg_conditions() {
    let source = "#[cfg(windows)]\n#[path = \"win_impl.rs\"]\nmod win;\n#[cfg_attr(test, cfg(any()))]\nfn a() { crate::x::one(); }\nfn b(c: C) {\n    #[cfg(not(all(unix, feature = \"f\")))]\n    { crate::x::two(); }\n    if cfg!(windows) { crate::x::three(); }\n    let _ = c.input();\n}\n#[cfg(windows)]\nmod inner {\n    #[cfg(true)]\n    fn e() { crate::x::four(); }\n}\n#[cfg(version(\"1.80\"))]\nfn d(c: C) -> u8 { c.root }\n";
    let facts = facts(source);
    let json = |cfg: &Option<super::cfg::Cfg>| serde_json::to_value(cfg).unwrap_or_default();
    let condition = |raw: &str| {
        let found = facts.dependency_references.iter();
        found
            .filter(|reference| reference.raw_path == raw)
            .map(|reference| json(&reference.cfg))
            .next()
    };
    let windows = serde_json::json!({"is": "windows"});
    assert_eq!(
        condition("crate::x::one"),
        Some(serde_json::json!({"any": [{"not": {"is": "test"}}, {"any": []}]}))
    );
    assert_eq!(
        condition("crate::x::two"),
        Some(serde_json::json!({"not": {"all": [{"is": "unix"}, {"equals": ["feature", "f"]}]}}))
    );
    assert_eq!(condition("crate::x::three"), Some(serde_json::Value::Null));
    assert_eq!(
        condition("crate::x::four"),
        Some(serde_json::json!({"all": [windows, {"all": []}]}))
    );
    assert_eq!(json(&facts.method_calls[0].cfg), serde_json::Value::Null);
    let unparsed = json(&facts.field_accesses[0].cfg);
    assert!(unparsed["unparsed"].is_string(), "{unparsed}");
    assert_eq!(json(&facts.module_files[0].cfg), windows);
}

/// A test carries the `cfg` conditions of the code it is in, its own
/// attributes and its module's included, so the lens can tell a test the
/// measured target does not compile.
#[test]
fn tests_carry_their_cfg_conditions() {
    let source = "#[cfg(windows)]\n#[test]\nfn own() {}\n#[test]\nfn plain() {}\n#[cfg(all(test, windows))]\nmod tests {\n    #[test]\n    fn inner() {}\n}\n";
    let facts = facts(source);
    let conditions = facts.tests.iter().map(|test| {
        let cfg = serde_json::to_value(&test.cfg).unwrap_or_default();
        (test.name.as_str(), cfg)
    });
    let windows = serde_json::json!({"is": "windows"});
    assert_eq!(
        conditions.collect::<Vec<_>>(),
        [
            ("own", windows.clone()),
            ("plain", serde_json::Value::Null),
            (
                "inner",
                serde_json::json!({"all": [{"is": "test"}, windows]})
            ),
        ]
    );
}
