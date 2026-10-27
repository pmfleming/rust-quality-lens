//! Source-comment association for unsafe operations; never a soundness proof.
use proc_macro2::Span;
use tree_sitter::{Node, Parser, Tree};

/// Parsed comment tokens and source coordinates for one authored file.
pub struct Rationales {
    source: String,
    tree: Tree,
    comments: Vec<(usize, usize)>,
}

impl Rationales {
    /// Parse Rust comment tokens, keeping strings and raw strings out of evidence.
    /// Returns `None` when a reliable syntax tree cannot be obtained.
    pub fn new(source: &str) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .ok()?;
        let tree = parser.parse(source, None)?;
        if tree.root_node().has_error() {
            return None;
        }
        let mut comments = Vec::new();
        collect_comments(tree.root_node(), &mut comments);
        Some(Self {
            source: source.into(),
            tree,
            comments,
        })
    }

    /// Recognize an adjacent comment group with a nonempty `SAFETY:` rationale.
    ///
    /// A group may precede the unsafe token or its same-line containing expression
    /// or statement (including wrapped call arguments and tail expressions).
    /// Blocks, blank lines, intervening statements, and trailing comments on
    /// earlier code break association.
    pub fn has_rationale(&self, span: Span) -> bool {
        let start = span.start();
        let Some(line_start) = line_offset(&self.source, start.line) else {
            return false;
        };
        let Some(line) = self.source[line_start..].lines().next() else {
            return false;
        };
        // proc-macro2 columns are character offsets, whereas tree-sitter uses bytes.
        let column = line
            .char_indices()
            .nth(start.column)
            .map_or(line.len(), |(byte, _)| byte);
        let token = line_start + column;
        let anchor = self.same_line_anchor(token, start.line);
        self.group_before(token) || (anchor != token && self.group_before(anchor))
    }

    fn same_line_anchor(&self, token: usize, line: usize) -> usize {
        let mut anchor = token;
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(token, token + 1);
        while let Some(current) = node {
            // Do not inherit a header's comment through a branch/closure body.
            if current.start_position().row + 1 != line || current.kind() == "block" {
                break;
            }
            if matches!(
                current.kind(),
                "let_declaration" | "expression_statement" | "impl_item"
            ) {
                return current.start_byte();
            }
            // A tail expression has no expression_statement node. Walk outward
            // through same-line wrappers until the containing block boundary.
            if current.kind().ends_with("_expression") {
                anchor = current.start_byte();
            }
            node = current.parent();
        }
        anchor
    }

    fn group_before(&self, mut anchor: usize) -> bool {
        let mut group = Vec::new();
        for &(start, end) in self.comments.iter().rev() {
            if end > anchor {
                continue;
            }
            if !self.adjacent_comment(start, end, anchor) {
                break;
            }
            group.push(&self.source[start..end]);
            anchor = start;
        }
        group.reverse();
        let text = group
            .iter()
            .map(|comment| comment_body(comment))
            .collect::<Vec<_>>()
            .join("\n");
        nonempty_marker(&text)
    }

    fn adjacent_comment(&self, start: usize, end: usize, anchor: usize) -> bool {
        let gap = &self.source[end..anchor];
        if !gap.chars().all(char::is_whitespace) || gap.bytes().filter(|b| *b == b'\n').count() > 1
        {
            return false;
        }
        let inline_block = self.source[start..end].starts_with("/*") && !gap.contains('\n');
        let prefix = &self.source[..start];
        inline_block
            || prefix
                .rsplit('\n')
                .next()
                .unwrap_or(prefix)
                .trim()
                .is_empty()
    }
}

fn comment_body(comment: &str) -> &str {
    comment
        .strip_prefix("//")
        .or_else(|| comment.strip_prefix("/*"))
        .unwrap_or(comment)
        .trim_end_matches("*/")
}

fn nonempty_marker(text: &str) -> bool {
    let lines = text
        .lines()
        .map(|line| line.trim().trim_start_matches('*').trim())
        .collect::<Vec<_>>();
    let Some(index) = lines.iter().position(|line| marker_tail(line).is_some()) else {
        return false;
    };
    let tail = marker_tail(lines[index]).unwrap_or_default();
    std::iter::once(tail)
        .chain(lines[index + 1..].iter().copied())
        .any(|line| !line.trim().is_empty())
}

fn marker_tail(line: &str) -> Option<&str> {
    line.get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("SAFETY:"))
        .map(|_| &line[7..])
}

fn line_offset(source: &str, line: usize) -> Option<usize> {
    if line == 0 {
        return None;
    }
    if line == 1 {
        return Some(0);
    }
    source
        .match_indices('\n')
        .nth(line - 2)
        .map(|(index, _)| index + 1)
}

fn collect_comments(node: Node<'_>, comments: &mut Vec<(usize, usize)>) {
    if matches!(node.kind(), "line_comment" | "block_comment") {
        comments.push((node.start_byte(), node.end_byte()));
        return;
    }
    for child in node.children(&mut node.walk()) {
        collect_comments(child, comments);
    }
}
