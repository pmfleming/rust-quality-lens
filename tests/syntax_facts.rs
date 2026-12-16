//! Syntax facts through the real CLI: Halstead counts, every clone engine,
//! and partial evidence when files do not parse.
#[path = "support/project.rs"]
pub mod project;
use anyhow::Context;
use project::Project;
use serde_json::Value;

/// A project named `name` with `source` in `src/lib.rs`.
fn fixture(name: &str, source: &str) -> anyhow::Result<Project> {
    Project::analysed(name, source, &format!("project_name = \"{name}\"\n"))
}

fn clone_fixture() -> anyhow::Result<Project> {
    let repeated = |name| {
        format!(
            r#"pub fn repeated_{name}(input: usize) -> usize {{
    let first = input + 1;
    let second = first + 2;
    let third = second + 3;
    let fourth = third + 4;
    if fourth > 10 {{
        fourth
    }} else {{
        input
    }}
}}
"#
        )
    };
    let project = fixture(
        "clone-confidence",
        &format!(
            "\npub mod alpha;\npub mod beta;\n\n{}\n{}",
            repeated("one"),
            repeated("two")
        ),
    )?;
    for (module, increment, threshold) in [("alpha", 1, 10), ("beta", 5, 30)] {
        let read = clone_function(&format!("read_{module}"), increment, threshold);
        let write = clone_function(&format!("write_{module}"), increment + 2, threshold + 10);
        project.write(&format!("src/{module}.rs"), &format!("\n{read}\n{write}"))?;
    }
    let duplicated_test = |threshold: usize| {
        format!(
            r#"
#[test]
fn duplicated_setup() {{
    let input = {threshold};
    let first = input + 1;
    let second = first + 2;
    let third = second + 3;
    assert!(third > input);
}}
"#
        )
    };
    project
        .write("tests/dup_a.rs", &duplicated_test(10))?
        .write("tests/dup_b.rs", &duplicated_test(20))?;
    Ok(project)
}
fn clone_function(name: &str, increment: usize, threshold: usize) -> String {
    let second = increment + 1;
    format!(
        r#"pub fn {name}(input: usize) -> usize {{
    let first = input + {increment};
    let second = first + {second};
    if second > {threshold} {{
        second
    }} else {{
        input
    }}
}}
"#
    )
}
#[test]
fn halstead_counts_survive_the_helper_and_artifact_pipeline() -> anyhow::Result<()> {
    let source = "fn f(x: i32) -> i32 { x + x + 1 }";
    let project = Project::library("halstead", source)?;
    project
        .write(
            "rqlens.toml",
            "project_name = \"halstead\"\nsource_roots = [\"src\"]\n[rust]\nidentity_resolution = \"disabled\"\n",
        )?
        .write("src/empty.rs", "// no tokens")?;
    let expected = serde_json::json!({
        "distinct_operators": 6, "total_operators": 7,
        "distinct_operands": 4, "total_operands": 7,
        "vocabulary": 10, "length": 14,
        "volume": 14.0 * 10_f64.log2(), "difficulty": 5.25,
        "effort": 5.25 * (14.0 * 10_f64.log2()),
    });
    for text in [
        source,
        "/// ignored\n#[inline]\nfn f ( x: i32 ) -> i32 {\n // ignored +\n x + x + 1\n}",
    ] {
        project.write("src/lib.rs", text)?;
        project.run(&["measure", "hotspots"])?;
        validate_halstead_report(&project, &expected)?;
    }
    Ok(())
}

/// The same code twice: in `nested` the helpers are declared inside `run`, in
/// `beside` next to it. Items declared in a function body are measured on
/// their own, so every function measures the same in both places.
#[test]
fn items_declared_in_a_function_are_measured_on_their_own() -> anyhow::Result<()> {
    const HELPERS: &str = "use std::cmp::max;
fn helper(value: u32) -> u32 {
    if value > 1 && value < 9 { value } else { 0 }
}
struct Counter(u32);
impl Counter {
    fn bump(&mut self, by: u32) -> u32 {
        match by { 0 => self.0, step => { self.0 = max(self.0, step); self.0 } }
    }
}
const LIMIT: u32 = if cfg!(unix) { 4 } else { 5 };
";
    const BODY: &str = "    let pick = |value: u32| if value > LIMIT { value } else { LIMIT };
    let mut counter = Counter(0);
    for value in values {
        counter.bump(helper(pick(*value)));
    }
    if flag { counter.0 } else { 0 }
}
";
    let signature = "pub fn run(flag: bool, values: &[u32]) -> u32 {\n";
    let nested = HELPERS.lines().map(|line| format!("    {line}\n"));
    let project = fixture("nested-items", "pub mod beside;\npub mod nested;\n")?;
    project
        .write("src/beside.rs", &format!("{HELPERS}{signature}{BODY}"))?
        .write(
            "src/nested.rs",
            &format!("{signature}{}{BODY}", nested.collect::<String>()),
        )?;
    project.run(&["measure", "hotspots"])?;
    let measures = |module: &str| {
        project.query(&format!(
            "SELECT f.function_name, f.sloc, f.cyclomatic_complexity, f.cognitive_complexity, f.branch_pressure, f.path_pressure, f.max_nesting_depth, f.score, h.distinct_operators, h.total_operators, h.distinct_operands, h.total_operands, h.effort FROM function_hotspot f JOIN halstead h ON h.kind = 'function' AND h.subject = f.qualified_name WHERE f.module_key = '{module}' ORDER BY f.function_name"
        ))
    };
    let beside = measures("beside")?;
    assert_eq!(
        beside
            .iter()
            .map(|row| row["function_name"].as_str())
            .collect::<Vec<_>>(),
        [Some("bump"), Some("helper"), Some("run")]
    );
    assert_eq!(measures("nested")?, beside);
    Ok(())
}

fn validate_halstead_report(project: &Project, expected: &Value) -> anyhow::Result<()> {
    let rows = project.query(
        "SELECT kind, path, distinct_operators, total_operators, distinct_operands, total_operands, vocabulary, length, volume, difficulty, effort FROM halstead",
    )?;
    let nonempty = rows
        .iter()
        .filter(|row| {
            !row["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with("empty.rs")
        })
        .collect::<Vec<_>>();
    assert_eq!(nonempty.len(), 2);
    for row in nonempty {
        let mut counts = row.clone();
        if let Some(object) = counts.as_object_mut() {
            object.remove("kind");
            object.remove("path");
        }
        assert_eq!(&counts, expected);
    }
    let empty = rows
        .iter()
        .find(|row| {
            row["path"]
                .as_str()
                .unwrap_or_default()
                .ends_with("empty.rs")
        })
        .context("empty module halstead")?;
    assert_eq!(empty["kind"], "module");
    assert_eq!(empty["length"], 0);
    assert_eq!(empty["effort"], 0.0);
    Ok(())
}

#[test]
fn clones_report_every_engine_with_source_scan_completeness() -> anyhow::Result<()> {
    let project = clone_fixture()?;
    project.run(&["measure", "clones"])?;
    let artifact = project.row("SELECT complete FROM artifact WHERE tool = 'clones'")?;
    assert_eq!(artifact["complete"], 1);
    let engines = project.query("SELECT DISTINCT engine FROM clone_group ORDER BY engine")?;
    for engine in ["ast", "module-responsibility", "test-ast", "token"] {
        assert!(
            engines.contains(&serde_json::json!({"engine": engine})),
            "{engine}: {engines:?}"
        );
    }
    let responsibility = project.query("SELECT g.hash, i.module_key FROM clone_group g JOIN clone_instance i ON i.hash = g.hash AND i.engine = g.engine WHERE g.engine = 'module-responsibility'",
    )?;
    for module in ["alpha", "beta"] {
        assert!(
            responsibility.iter().any(|row| row["module_key"] == module),
            "{module}: {responsibility:?}"
        );
    }
    let summary = project.row("SELECT * FROM clone_summary")?;
    assert!(summary["duplication_percent"].as_f64().is_some());
    assert!(
        summary["source_nonblank_line_count"]
            .as_u64()
            .is_some_and(|lines| lines > 0)
    );

    Ok(())
}
#[test]
fn syntax_failures_preserve_partial_source_evidence() -> anyhow::Result<()> {
    let project = fixture(
        "syntax-error-fixture",
        "//! Partially measurable crate.\n\npub fn recovered(flag: bool) -> bool {\n    if flag { true } else { false }\n}\n\npub fn broken( {\n    // source metrics survive\n",
    )?;
    project.run(&["measure", "hotspots"])?;

    let row = project.row("SELECT * FROM module_hotspot")?;
    assert_eq!(row["syntax_backend"], "tree-sitter-rust");
    assert!(
        row["parse_status"]
            .as_str()
            .context("fixture value")?
            .starts_with("parse_error:")
    );
    assert_eq!(row["sloc"], 4);
    assert_eq!(row["cloc"], 2);
    assert!(row["score"].is_null());
    assert_eq!(row["risk_level"], "unknown");
    assert!(row["cyclomatic_sum"].as_u64().is_some());
    let function =
        project.row("SELECT * FROM function_hotspot WHERE function_name = 'recovered'")?;
    assert_eq!(function["syntax_backend"], "tree-sitter-rust");
    assert_eq!(function["cyclomatic_complexity"], 2);
    assert_eq!(function["cognitive_complexity"], 2);
    assert!(function["score"].is_null());
    // Recovered syntax never yields Halstead counts or score components.
    assert!(project.query("SELECT * FROM halstead")?.is_empty());
    assert!(project.query("SELECT * FROM score_component")?.is_empty());
    let observed =
        project.query("SELECT name, count FROM artifact_input WHERE tool = 'hotspots'")?;
    for (name, count) in [
        ("rust_syntax_fact_files", 0),
        ("partial_source_metric_files", 1),
        ("tree_sitter_fallback_files", 1),
    ] {
        assert!(
            observed.contains(&serde_json::json!({"name": name, "count": count})),
            "{name}: {observed:?}"
        );
    }
    assert_eq!(
        project.row("SELECT complete FROM artifact WHERE tool = 'hotspots'")?["complete"],
        0
    );

    Ok(())
}
