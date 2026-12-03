use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;

use crate::config::LensConfig;
use crate::facts::{AstCloneFact, FileFacts, RunContext, ast_clone_facts_for_files};
use crate::measurement::{Produced, Rows};
use crate::schema::{CloneGroup, CloneInstance as InstanceRow, CloneSummary, ScoreComponent};
use crate::util::{normalize_slashes, project_relative_path, round2};
mod responsibility;
use responsibility::module_responsibility_rows;
mod token;
use token::token_clone_rows;

struct CloneInstance {
    file_path: String,
    start_line: usize,
    end_line: usize,
    snippet: String,
}

const CLONE_WINDOW_TOKENS: usize = 50;
const MIN_CLONE_LINE_SPAN: usize = 5;
const MIN_RESPONSIBILITY_LINES: usize = 8;
const DUPLICATION_MODEL_VERSION: usize = 2;

/// Clone groups with their members and score components.
#[derive(Default)]
struct Groups {
    groups: Vec<CloneGroup>,
    instances: Vec<InstanceRow>,
    components: Vec<ScoreComponent>,
}

impl Groups {
    fn component(&mut self, group: &CloneGroup, signal: &str, raw: f64, contribution: f64) {
        self.components.push(ScoreComponent {
            kind: format!("clone:{}", group.engine),
            path: String::new(),
            subject: group.hash.clone(),
            signal: signal.into(),
            raw,
            contribution,
        });
    }
}

fn group(
    engine: &str,
    hash: String,
    score: f64,
    instances: usize,
    files: usize,
    signals: String,
) -> CloneGroup {
    CloneGroup {
        engine: engine.into(),
        hash,
        score,
        instance_count: instances,
        file_count: files,
        signals,
        ..CloneGroup::default()
    }
}

fn instance(group: &CloneGroup, path: String) -> InstanceRow {
    InstanceRow {
        engine: group.engine.clone(),
        hash: group.hash.clone(),
        path,
        ..InstanceRow::default()
    }
}

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Result<Produced> {
    let mut groups = Groups::default();
    let token_confidence =
        token_clone_rows(&mut groups, &context.source_files, &context.source_facts)?;
    let all_ast_facts = ast_clone_facts_for_files(config, &context.correctness_files)?;
    let source_files = context
        .source_files
        .iter()
        .map(normalize_slashes)
        .collect::<HashSet<_>>();
    let source_ast_facts = all_ast_facts
        .iter()
        .filter(|fact| source_files.contains(&normalize_slashes(&fact.file)));
    ast_clone_rows(&mut groups, config, source_ast_facts, false);
    module_responsibility_rows(&mut groups, &context.source_facts);
    test_ast_clone_rows(
        &mut groups,
        config,
        &context.correctness_facts,
        &all_ast_facts,
    );
    groups
        .groups
        .sort_by(|left, right| right.score.total_cmp(&left.score));
    let summary = duplication_summary(&groups.instances, &context.source_facts);
    let mut rows = Rows::default();
    rows.add(groups.groups)
        .add(groups.instances)
        .add(groups.components)
        .add(vec![summary]);
    // Unreadable files make the token scan, and so the artifact, partial.
    Ok(if token_confidence["complete"] == true {
        Produced::rows(rows)
    } else {
        Produced::rows_with_confidence(rows, token_confidence)
    })
}

/// Nonblank token-clone lines over measured nonblank source lines.
fn duplication_summary(instances: &[InstanceRow], facts: &[FileFacts]) -> CloneSummary {
    let mut duplicate_lines = BTreeSet::new();
    for instance in instances
        .iter()
        .filter(|instance| instance.engine == "token")
    {
        let (Some(start), Some(end)) = (instance.start_line, instance.end_line) else {
            continue;
        };
        // Clone spans include whitespace; the denominator counts nonblank lines.
        for (offset, text) in instance
            .snippet
            .as_deref()
            .unwrap_or_default()
            .lines()
            .enumerate()
        {
            let line = start + offset;
            if line <= end && !text.trim().is_empty() {
                duplicate_lines.insert((instance.path.as_str(), line));
            }
        }
    }
    let source_lines = facts
        .iter()
        .map(|fact| fact.source.source_nonblank_line_count)
        .sum::<usize>();
    CloneSummary {
        duplicated_line_count: duplicate_lines.len(),
        source_nonblank_line_count: source_lines,
        duplication_percent: if source_lines == 0 {
            0.0
        } else {
            round2(duplicate_lines.len() as f64 / source_lines as f64 * 100.0)
        },
        duplication_model_version: DUPLICATION_MODEL_VERSION,
    }
}

fn ast_clone_rows<'a>(
    groups: &mut Groups,
    config: &LensConfig,
    facts: impl Iterator<Item = &'a AstCloneFact>,
    is_test: bool,
) {
    let mut by_hash: BTreeMap<String, Vec<&AstCloneFact>> = BTreeMap::new();
    for fact in facts {
        by_hash.entry(fact.ast_hash.clone()).or_default().push(fact);
    }
    for (hash, facts) in by_hash {
        ast_clone_row(groups, config, hash, facts, is_test);
    }
}

fn ast_clone_row(
    groups: &mut Groups,
    config: &LensConfig,
    hash: String,
    facts: Vec<&AstCloneFact>,
    is_test: bool,
) {
    let max_line_span = facts
        .iter()
        .map(|fact| fact.end_line.saturating_sub(fact.start_line) + 1)
        .max()
        .unwrap_or(0);
    if facts.len() < 2 || max_line_span < MIN_CLONE_LINE_SPAN {
        return;
    }
    let file_count = facts
        .iter()
        .map(|fact| normalize_slashes(&fact.file))
        .collect::<HashSet<_>>()
        .len();
    let base = facts.len() as f64 * max_line_span as f64;
    let (engine, score, signals) = ast_score(is_test, file_count, base);
    let mut row = group(engine, hash, score, facts.len(), file_count, signals);
    row.max_line_span = Some(max_line_span);
    row.node_count = facts.iter().map(|fact| fact.node_count).max();
    if is_test {
        groups.component(&row, "test_instances_x_span", base, score);
    } else {
        groups.component(&row, "instances_x_span", base, round2(base));
        groups.component(
            &row,
            "cross_file_factor",
            file_count as f64,
            round2(score - base),
        );
    }
    for fact in facts {
        groups.instances.push(InstanceRow {
            module_path: Some(project_relative_path(&config.project_root, &fact.file)),
            name: Some(fact.name.clone()),
            qualified_name: Some(fact.qualified_name.clone()),
            start_line: Some(fact.start_line),
            end_line: Some(fact.end_line),
            node_count: Some(fact.node_count),
            snippet: Some(snippet_for_range(
                &fact.file,
                fact.start_line,
                fact.end_line,
            )),
            ..instance(&row, normalize_slashes(&fact.file))
        });
    }
    groups.groups.push(row);
}

/// Engine, score and signal of an AST clone group of `base` instance lines
/// spread over `file_count` files; test bodies weigh double.
fn ast_score(is_test: bool, file_count: usize, base: f64) -> (&'static str, f64, String) {
    let files = (file_count >= 2).then_some(file_count);
    if is_test {
        let signals = files.map_or_else(
            || "same-file duplicated test body shape".to_string(),
            |files| format!("duplicated test body shape x{files}"),
        );
        ("test-ast", round2(base * 2.0), signals)
    } else {
        let signals = files.map_or_else(
            || "ast same-file repeat".to_string(),
            |files| format!("ast cross-file x{files}"),
        );
        let score = round2(base * ast_cross_file_factor(file_count));
        ("ast", score, signals)
    }
}

fn ast_cross_file_factor(file_count: usize) -> f64 {
    if file_count >= 2 { 1.5 } else { 1.0 }
}

fn test_ast_clone_rows(
    groups: &mut Groups,
    config: &LensConfig,
    facts: &[FileFacts],
    ast_facts: &[AstCloneFact],
) {
    let mut tests = HashSet::new();
    for fact in facts {
        for test in &fact.items.tests {
            tests.insert((normalize_slashes(&test.path), test.name.clone()));
        }
    }
    ast_clone_rows(
        groups,
        config,
        ast_facts
            .iter()
            .filter(|fact| tests.contains(&(normalize_slashes(&fact.file), fact.name.clone()))),
        true,
    );
}

fn snippet_for_range(path: &str, start_line: usize, end_line: usize) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    text.lines()
        .skip(start_line.saturating_sub(1))
        .take(end_line.saturating_sub(start_line) + 1)
        .collect::<Vec<_>>()
        .join("\n")
}

fn non_overlapping_clone_instances(mut instances: Vec<CloneInstance>) -> Vec<CloneInstance> {
    instances.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.end_line.cmp(&b.end_line))
    });
    let mut retained: Vec<CloneInstance> = Vec::new();
    let mut last_by_file: HashMap<String, usize> = HashMap::new();
    for instance in instances {
        let last_end = last_by_file
            .get(&instance.file_path)
            .copied()
            .unwrap_or_default();
        if instance.start_line <= last_end {
            continue;
        }
        last_by_file.insert(instance.file_path.clone(), instance.end_line);
        retained.push(instance);
    }
    retained
}

#[cfg(test)]
mod tests {
    use super::CloneInstance;
    use super::token::{add_file_windows, declaration_only_instance};
    use crate::{facts::RunContext, test_support::source_project, tool::MeasureTool};
    use regex::Regex;
    use std::{collections::HashMap, path::Path};

    #[test]
    fn duplication_counts_unique_nonblank_token_clone_lines() -> anyhow::Result<()> {
        let source = "fn one() {\n\n    \n    run();\n}\nfn two() {\n\n    run();\n}\n";
        let (_root, config) = source_project(Some(source))?;
        let context = RunContext::new(&config, &[MeasureTool::Hotspots])?;
        let group = super::group("token", "h".into(), 10.0, 2, 1, String::new());
        let mut member = super::instance(
            &group,
            crate::util::normalize_slashes(&context.source_files[0]),
        );
        member.start_line = Some(1);
        member.end_line = Some(9);
        member.snippet = Some(source.into());
        let ast = super::instance(
            &super::group("ast", "a".into(), 1.0, 1, 1, String::new()),
            member.path.clone(),
        );
        let summary =
            super::duplication_summary(&[member.clone(), member, ast], &context.source_facts);
        assert_eq!(summary.duplicated_line_count, 6);
        assert_eq!(summary.source_nonblank_line_count, 6);
        assert_eq!(summary.duplication_percent, 100.0);
        assert_eq!(
            super::duplication_summary(&[], &[]).duplication_percent,
            0.0
        );
        Ok(())
    }

    #[test]
    fn token_clones_require_executable_function_spans() -> anyhow::Result<()> {
        let declaration = CloneInstance {
            file_path: "src/lib.rs".to_string(),
            start_line: 1,
            end_line: 5,
            snippet: "pub struct Demo {\nname: String,\ncount: usize,\n}".to_string(),
        };
        let executable = CloneInstance {
            file_path: "src/lib.rs".to_string(),
            start_line: 1,
            end_line: 5,
            snippet: "fn run() {\nservice.call();\n}".to_string(),
        };
        assert!(declaration_only_instance(&declaration));
        assert!(!declaration_only_instance(&executable));
        let source = r#"fn calculate(input: usize) -> usize {
    let one = input + 1;
    let two = one + 2;
    let three = two + 3;
    let four = three + 4;
    let five = four + 5;
    let six = five + 6;
    let seven = six + 7;
    let eight = seven + 8;
    eight
}"#;
        let token_re = Regex::new(
            r"[A-Za-z_][A-Za-z0-9_]*|\d+|::|->|=>|==|!=|<=|>=|&&|\|\||[{}\(\)\[\];,.:+\-*/%&|^!<>=?]",
        )?;
        let mut outside = HashMap::new();
        add_file_windows(
            &mut outside,
            Path::new("src/lib.rs"),
            source,
            &token_re,
            &[],
        );
        assert!(outside.is_empty());

        let mut inside = HashMap::new();
        add_file_windows(
            &mut inside,
            Path::new("src/lib.rs"),
            source,
            &token_re,
            &[(1, 11)],
        );
        assert!(!inside.is_empty());
        Ok(())
    }
}
