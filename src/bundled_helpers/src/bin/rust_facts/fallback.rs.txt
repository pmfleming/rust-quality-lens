//! Facts from tree-sitter when syn cannot parse a file: functions and their
//! complexity, without the item inventory.
use super::{FactVisitor, FileFacts, FunctionFact, LineSpan};
use rust_quality_lens_helpers::{module_key_for_path, normalize_path};
use std::collections::BTreeSet;

pub(super) fn tree_sitter_fallback(path: &str, content: &str, syn_error: &str) -> FileFacts {
    let mut facts =
        FactVisitor::new(path, content).into_facts_with_status(format!("parse_error: {syn_error}"));
    let mut parser = tree_sitter::Parser::new();
    let language = tree_sitter_rust::LANGUAGE.into();
    if let Err(error) = parser.set_language(&language) {
        facts
            .unsupported_patterns
            .push(format!("tree-sitter-rust initialization failed: {error}"));
        return facts;
    }
    let Some(tree) = parser.parse(content, None) else {
        facts
            .unsupported_patterns
            .push("tree-sitter-rust did not return a syntax tree".to_string());
        return facts;
    };

    let root = tree.root_node();
    facts.syntax_backend = "tree-sitter-rust".to_string();
    facts.syntax_error_count = tree_sitter_error_count(root);
    facts.functions = tree_sitter_functions(root, content, path);
    facts.function_count = facts.functions.len();
    facts.parse_status = format!(
        "parse_error: {syn_error}; tree_sitter_recovered=true; tree_sitter_error_nodes={}",
        facts.syntax_error_count
    );
    facts
}

pub(super) fn tree_sitter_error_count(node: tree_sitter::Node<'_>) -> usize {
    let mut count = usize::from(node.is_error() || node.is_missing());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        count += tree_sitter_error_count(child);
    }
    count
}

pub(super) fn tree_sitter_functions(
    node: tree_sitter::Node<'_>,
    source: &str,
    path: &str,
) -> Vec<FunctionFact> {
    let mut functions = Vec::new();
    collect_tree_sitter_functions(node, source.as_bytes(), path, &mut functions);
    functions
}

pub(super) fn collect_tree_sitter_functions(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    path: &str,
    functions: &mut Vec<FunctionFact>,
) {
    if node.kind() == "function_item"
        && let (Some(name_node), Some(body)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("body"),
        )
        && let Ok(name) = name_node.utf8_text(source)
    {
        let (module_key, owner) = tree_sitter_function_context(node, source, path);
        let qualified_name = owner.map_or_else(
            || format!("{module_key}::{name}"),
            |owner| format!("{module_key}::{owner}::{name}"),
        );
        let mut complexity = TreeSitterComplexity {
            cyclomatic_complexity: 1,
            ..TreeSitterComplexity::default()
        };
        tree_sitter_complexity(body, 0, &mut complexity);
        let start_line = node.start_position().row + 1;
        let end_line = body.end_position().row + 1;
        let nested_item_lines = tree_sitter_item_lines(node, body);
        functions.push(FunctionFact {
            name: name.to_string(),
            qualified_name,
            module_key,
            path: normalize_path(path),
            start_line,
            end_line,
            source_line_count: LineSpan::own_line_count(start_line, end_line, &nested_item_lines),
            nested_item_lines,
            branch_pressure: 0,
            path_pressure: 0,
            max_nesting_depth: 0,
            cyclomatic_complexity: complexity.cyclomatic_complexity,
            cognitive_complexity: complexity.cognitive_complexity,
            halstead: None,
            check_count: 0,
            calls: Vec::new(),
        });
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_tree_sitter_functions(child, source, path, functions);
    }
}

pub(super) fn tree_sitter_function_context(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    path: &str,
) -> (String, Option<String>) {
    let base = module_key_for_path(path);
    let mut modules = Vec::new();
    let mut owner = None;
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        match parent.kind() {
            "mod_item" => modules.extend(tree_sitter_field_text(parent, "name", source)),
            "impl_item" if owner.is_none() => {
                owner = tree_sitter_field_text(parent, "type", source)
                    .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            _ => {}
        }
        ancestor = parent.parent();
    }
    modules.reverse();
    (tree_sitter_module_key(base, modules), owner)
}

pub(super) fn tree_sitter_field_text(
    node: tree_sitter::Node<'_>,
    field: &str,
    source: &[u8],
) -> Option<String> {
    node.child_by_field_name(field)?
        .utf8_text(source)
        .ok()
        .map(str::to_string)
}

pub(super) fn tree_sitter_module_key(base: String, modules: Vec<String>) -> String {
    if modules.is_empty() {
        return base;
    }
    let prefix = (!matches!(base.as_str(), "lib" | "main")).then_some(base);
    prefix
        .into_iter()
        .chain(modules)
        .collect::<Vec<_>>()
        .join("::")
}

#[derive(Default)]
pub(super) struct TreeSitterComplexity {
    cyclomatic_complexity: usize,
    cognitive_complexity: usize,
}

pub(super) fn tree_sitter_complexity(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) {
    let child_nesting = update_tree_sitter_complexity(node, nesting, metrics);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !is_tree_sitter_item(child) {
            tree_sitter_complexity(child, child_nesting, metrics);
        }
    }
}

/// Whether `node` is an item: declared in a function body, it is measured on
/// its own and is no part of the function.
fn is_tree_sitter_item(node: tree_sitter::Node<'_>) -> bool {
    matches!(
        node.kind(),
        "function_item"
            | "function_signature_item"
            | "impl_item"
            | "trait_item"
            | "mod_item"
            | "foreign_mod_item"
            | "const_item"
            | "static_item"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "use_declaration"
            | "extern_crate_declaration"
            | "macro_definition"
    )
}

/// The lines of the outermost items declared in `body` that hold no token of
/// `function` outside them. Unlike syn, tree-sitter leaves an item's outer
/// attributes outside it, so they stay with the function.
fn tree_sitter_item_lines(
    function: tree_sitter::Node<'_>,
    body: tree_sitter::Node<'_>,
) -> Vec<LineSpan> {
    let mut items = Vec::new();
    collect_tree_sitter_items(body, &mut items);
    if items.is_empty() {
        return Vec::new();
    }
    let mut own = BTreeSet::new();
    tree_sitter_own_lines(function, &items, &mut own);
    LineSpan::runs(
        items
            .iter()
            .flat_map(|item| item.start_position().row + 1..=item.end_position().row + 1)
            .filter(|line| !own.contains(line))
            .collect(),
    )
}

fn collect_tree_sitter_items<'tree>(
    node: tree_sitter::Node<'tree>,
    items: &mut Vec<tree_sitter::Node<'tree>>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if is_tree_sitter_item(child) {
            items.push(child);
        } else {
            collect_tree_sitter_items(child, items);
        }
    }
}

fn tree_sitter_own_lines(
    node: tree_sitter::Node<'_>,
    items: &[tree_sitter::Node<'_>],
    lines: &mut BTreeSet<usize>,
) {
    if items.contains(&node) {
        return;
    }
    if node.child_count() == 0 {
        lines.insert(node.start_position().row + 1);
        lines.insert(node.end_position().row + 1);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        tree_sitter_own_lines(child, items, lines);
    }
}

pub(super) fn update_tree_sitter_complexity(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    match node.kind() {
        "if_expression" => update_tree_sitter_if(node, nesting, metrics),
        "for_expression" | "while_expression" | "loop_expression" => {
            update_tree_sitter_structure(nesting, true, metrics)
        }
        "match_expression" => update_tree_sitter_structure(nesting, false, metrics),
        "match_arm" | "try_expression" => {
            metrics.cyclomatic_complexity += 1;
            nesting
        }
        "match_pattern" if node.child_by_field_name("condition").is_some() => {
            metrics.cyclomatic_complexity += 1;
            metrics.cognitive_complexity += 1;
            nesting
        }
        "let_chain" => {
            let decision_count = node.named_child_count().saturating_sub(1);
            metrics.cyclomatic_complexity += decision_count;
            metrics.cognitive_complexity += usize::from(decision_count > 0);
            nesting
        }
        "else_clause" => {
            metrics.cognitive_complexity += 1;
            nesting
        }
        "closure_expression" => nesting + 1,
        "binary_expression" => {
            update_tree_sitter_binary(node, metrics);
            nesting
        }
        "break_expression" | "continue_expression" => {
            metrics.cognitive_complexity += usize::from(tree_sitter_has_label(node));
            nesting
        }
        _ => nesting,
    }
}

pub(super) fn update_tree_sitter_if(
    node: tree_sitter::Node<'_>,
    nesting: usize,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    metrics.cyclomatic_complexity += 1;
    if node
        .parent()
        .is_some_and(|parent| parent.kind() == "else_clause")
    {
        return nesting;
    }
    metrics.cognitive_complexity += 1 + nesting;
    nesting + 1
}

pub(super) fn update_tree_sitter_structure(
    nesting: usize,
    cyclomatic_increment: bool,
    metrics: &mut TreeSitterComplexity,
) -> usize {
    metrics.cyclomatic_complexity += usize::from(cyclomatic_increment);
    metrics.cognitive_complexity += 1 + nesting;
    nesting + 1
}

pub(super) fn update_tree_sitter_binary(
    node: tree_sitter::Node<'_>,
    metrics: &mut TreeSitterComplexity,
) {
    if tree_sitter_logical_operator(node).is_none() {
        return;
    }
    metrics.cyclomatic_complexity += 1;
    let parent_is_logical = node
        .parent()
        .is_some_and(|parent| tree_sitter_logical_operator(parent).is_some());
    if !parent_is_logical {
        metrics.cognitive_complexity += tree_sitter_logical_sequence(node);
    }
}

pub(super) fn tree_sitter_has_label(node: tree_sitter::Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| child.kind() == "label")
}

pub(super) fn tree_sitter_logical_operator(node: tree_sitter::Node<'_>) -> Option<&'static str> {
    if node.kind() != "binary_expression" {
        return None;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find_map(|child| match child.kind() {
            "&&" => Some("&&"),
            "||" => Some("||"),
            _ => None,
        })
}

pub(super) fn tree_sitter_logical_sequence(node: tree_sitter::Node<'_>) -> usize {
    fn collect(node: tree_sitter::Node<'_>, operators: &mut Vec<&'static str>) {
        if let Some(operator) = tree_sitter_logical_operator(node) {
            let mut cursor = node.walk();
            let children = node.named_children(&mut cursor).collect::<Vec<_>>();
            if let Some(left) = children.first() {
                collect(*left, operators);
            }
            operators.push(operator);
            if let Some(right) = children.last()
                && children.len() > 1
            {
                collect(*right, operators);
            }
        }
    }

    let mut operators = Vec::new();
    collect(node, &mut operators);
    usize::from(!operators.is_empty())
        + operators
            .array_windows::<2>()
            .filter(|pair| pair[0] != pair[1])
            .count()
}
