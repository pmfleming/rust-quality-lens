//! Token-window clones: normalized 50-token windows repeated across function
//! bodies, coalesced into groups.
//!
//! Windows compare by shape and by the names that carry their meaning:
//! fields, methods, path segments and keys keep their spelling, while local
//! names, literals and comments are normalized ([`names`]).
//!
//! Each file's normalized tokens are joined by `|` into one string, so a
//! window's key, the `|`-joined tokens that name it, is a slice of that string
//! and windows that never repeat allocate nothing. Members are kept as line
//! spans; snippets are cut once, for the groups that survive, from the copy of
//! the file read for its tokens.
use super::{
    CLONE_WINDOW_TOKENS, CloneInstance, Groups, MIN_CLONE_LINE_SPAN, distinct, group, instance,
};
use crate::facts::FileFacts;
use crate::measurement::source_scan_confidence_with_errors;
use crate::util::{normalize_slashes, round2, stable_hash};
use anyhow::Result;
use regex::Regex;
use std::collections::HashMap;
use std::fs;

mod names;

const TOKEN_PATTERN: &str =
    r"[A-Za-z_][A-Za-z0-9_]*|\d+|::|->|=>|==|!=|<=|>=|&&|\|\||[{}\(\)\[\];,.:+\-*/%&|^!<>=?]";

pub(super) fn token_clone_rows(
    groups: &mut Groups,
    files: &[std::path::PathBuf],
    facts: &[FileFacts],
) -> Result<serde_json::Value> {
    let token_re = Regex::new(TOKEN_PATTERN)?;
    let function_ranges = function_ranges_by_path(facts);
    let mut sources = Vec::new();
    let mut read_errors = Vec::new();
    for file in files {
        let path = normalize_slashes(file);
        match fs::read_to_string(file) {
            Ok(text) => {
                let ranges = function_ranges.get(&path).map(Vec::as_slice);
                sources.push(TokenFile::new(
                    path,
                    text,
                    &token_re,
                    ranges.unwrap_or_default(),
                ));
            }
            Err(error) => read_errors.push(format!("{path}: {error}")),
        }
    }
    let mut lines = SourceLines::new(&sources);
    for (key, spans) in coalesce_clone_groups(&sources) {
        let instances = spans.into_iter().map(|span| lines.instance(span)).collect();
        token_clone_row(groups, key, instances);
    }
    Ok(source_scan_confidence_with_errors(files, read_errors))
}

fn function_ranges_by_path(facts: &[FileFacts]) -> HashMap<String, Vec<(usize, usize)>> {
    let mut ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for fact in facts {
        ranges
            .entry(normalize_slashes(&fact.path))
            .or_default()
            .extend(
                fact.items
                    .functions
                    .iter()
                    .map(|function| (function.start_line, function.end_line)),
            );
    }
    ranges
}

/// One readable source file: its text, its normalized tokens joined by `|`,
/// and the windows that lie inside a function.
pub(super) struct TokenFile {
    path: String,
    text: String,
    joined: String,
    /// Per token: where it starts in `joined` and its 1-based line.
    tokens: Vec<(usize, usize)>,
    /// Index of the first token of every window inside a function.
    windows: Vec<usize>,
}

impl TokenFile {
    pub(super) fn new(
        path: String,
        text: String,
        token_re: &Regex,
        function_ranges: &[(usize, usize)],
    ) -> Self {
        let mut joined = String::new();
        let mut tokens = Vec::new();
        names::scan(&text, token_re, |token, line, kept| {
            if !tokens.is_empty() {
                joined.push('|');
            }
            tokens.push((joined.len(), line));
            push_token(&mut joined, token, kept);
        });
        let functions = Functions::new(function_ranges);
        let count = (tokens.len() + 1).saturating_sub(CLONE_WINDOW_TOKENS);
        let windows = (0..count)
            .filter(|&first| {
                let (start, end) = (tokens[first].1, tokens[first + CLONE_WINDOW_TOKENS - 1].1);
                end.saturating_sub(start) + 1 >= 3 && functions.contain(start, end)
            })
            .collect();
        Self {
            path,
            text,
            joined,
            tokens,
            windows,
        }
    }

    /// The `|`-joined normalized tokens of the window starting at `first`.
    fn key(&self, first: usize) -> &str {
        let start = self.tokens[first].0;
        let end = self
            .tokens
            .get(first + CLONE_WINDOW_TOKENS)
            .map_or(self.joined.len(), |(next, _)| next - 1);
        &self.joined[start..end]
    }

    fn span(&self, file: usize, first: usize) -> Span {
        Span {
            file,
            start_line: self.tokens[first].1,
            end_line: self.tokens[first + CLONE_WINDOW_TOKENS - 1].1,
        }
    }
}

/// Function line ranges sorted by start, with the furthest end among each
/// range and those before it: a span lies inside some function exactly when
/// the furthest end of the functions starting at or before it reaches its end.
struct Functions {
    starts: Vec<usize>,
    furthest_end: Vec<usize>,
}

impl Functions {
    fn new(ranges: &[(usize, usize)]) -> Self {
        let mut ranges = ranges.to_vec();
        ranges.sort_unstable();
        let mut furthest = 0;
        let furthest_end = ranges
            .iter()
            .map(|(_, end)| {
                furthest = furthest.max(*end);
                furthest
            })
            .collect();
        Self {
            starts: ranges.iter().map(|(start, _)| *start).collect(),
            furthest_end,
        }
    }

    fn contain(&self, start: usize, end: usize) -> bool {
        let before = self.starts.partition_point(|first| *first <= start);
        before > 0 && end <= self.furthest_end[before - 1]
    }
}

/// A window or clone member: lines `start_line..=end_line` of `sources[file]`.
#[derive(Clone, Copy)]
pub(super) struct Span {
    file: usize,
    start_line: usize,
    end_line: usize,
}

/// Appends `token` to a key as windows compare it: an identifier becomes `ID`
/// unless it is a keyword, or is `kept` and is written after `#` (which no
/// token contains, so it never equals a normalized token); a number becomes
/// `LIT`; anything else stays.
fn push_token(joined: &mut String, token: &str, kept: bool) {
    const KEYWORDS: &[&str] = &[
        "fn", "let", "pub", "struct", "enum", "impl", "if", "match", "for", "while", "loop", "use",
        "mod", "return", "Self", "self",
    ];
    if names::is_identifier(token) && !KEYWORDS.contains(&token) {
        if kept {
            joined.push('#');
            joined.push_str(token);
        } else {
            joined.push_str("ID");
        }
    } else if token.chars().all(|character| character.is_ascii_digit()) {
        joined.push_str("LIT");
    } else {
        joined.push_str(token);
    }
}

/// Windows grouped by key, keeping only keys with two or more
/// non-overlapping members, in key order; then, in that order, each merged
/// into the first earlier group it overlaps member by member, or kept as a
/// new group.
pub(super) fn coalesce_clone_groups(sources: &[TokenFile]) -> Vec<(&str, Vec<Span>)> {
    let mut windows: HashMap<&str, Vec<Span>> = HashMap::new();
    for (file, source) in sources.iter().enumerate() {
        for &first in &source.windows {
            windows
                .entry(source.key(first))
                .or_default()
                .push(source.span(file, first));
        }
    }
    let mut repeated = windows
        .into_iter()
        .filter(|(_, spans)| spans.len() >= 2)
        .map(|(key, spans)| (key, non_overlapping(sources, spans)))
        .filter(|(_, spans)| spans.len() >= 2)
        .collect::<Vec<_>>();
    repeated.sort_unstable_by(|left, right| left.0.cmp(right.0));
    let mut groups: Vec<(&str, Vec<Span>)> = Vec::new();
    // Groups by their members' files: only a group with the same files in
    // the same order can overlap.
    let mut by_files: HashMap<Vec<&str>, Vec<usize>> = HashMap::new();
    for (key, spans) in repeated {
        let files = spans
            .iter()
            .map(|span| sources[span.file].path.as_str())
            .collect::<Vec<_>>();
        let candidates = by_files.entry(files).or_default();
        let overlapping = candidates
            .iter()
            .copied()
            .find(|&index| overlap(&groups[index].1, &spans));
        if let Some(index) = overlapping {
            merge(&mut groups[index].1, &spans);
        } else {
            candidates.push(groups.len());
            groups.push((key, spans));
        }
    }
    groups
}

/// `spans` by file path and lines, without any that starts within the one
/// kept before it in the same file.
fn non_overlapping(sources: &[TokenFile], mut spans: Vec<Span>) -> Vec<Span> {
    let path = |span: &Span| sources[span.file].path.as_str();
    spans.sort_by(|a, b| {
        path(a)
            .cmp(path(b))
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.end_line.cmp(&b.end_line))
    });
    let mut last_by_file: HashMap<&str, usize> = HashMap::new();
    spans.retain(|span| {
        let last_end = last_by_file.get(path(span)).copied().unwrap_or_default();
        if span.start_line <= last_end {
            return false;
        }
        last_by_file.insert(path(span), span.end_line);
        true
    });
    spans
}

/// Whether each member of `left` touches or overlaps its counterpart in
/// `right`, whose files are the same.
fn overlap(left: &[Span], right: &[Span]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.start_line <= right.end_line.saturating_add(1)
                && right.start_line <= left.end_line.saturating_add(1)
        })
}

fn merge(existing: &mut [Span], incoming: &[Span]) {
    for (existing, incoming) in existing.iter_mut().zip(incoming) {
        existing.start_line = existing.start_line.min(incoming.start_line);
        existing.end_line = existing.end_line.max(incoming.end_line);
    }
}

/// The lines of each source file, split when a member first needs them.
struct SourceLines<'a> {
    sources: &'a [TokenFile],
    lines: HashMap<usize, Vec<&'a str>>,
}

impl<'a> SourceLines<'a> {
    fn new(sources: &'a [TokenFile]) -> Self {
        Self {
            sources,
            lines: HashMap::new(),
        }
    }

    fn instance(&mut self, span: Span) -> CloneInstance {
        let source = &self.sources[span.file];
        let lines = self
            .lines
            .entry(span.file)
            .or_insert_with(|| source.text.lines().collect());
        CloneInstance {
            file_path: source.path.clone(),
            start_line: span.start_line,
            end_line: span.end_line,
            snippet: lines[span.start_line - 1..span.end_line.min(lines.len())].join("\n"),
        }
    }
}

pub(super) fn token_clone_row(groups: &mut Groups, key: &str, instances: Vec<CloneInstance>) {
    let instances = instances
        .into_iter()
        .filter(|instance| !declaration_only_instance(instance))
        .collect::<Vec<_>>();
    if instances.len() < 2 {
        return;
    }
    let file_count = distinct(instances.iter().map(|instance| &instance.file_path));
    let max_line_span = instances
        .iter()
        .map(|instance| instance.end_line - instance.start_line + 1)
        .max()
        .unwrap_or_default();
    if max_line_span < MIN_CLONE_LINE_SPAN {
        return;
    }
    let score = round2(instances.len() as f64 * 5.0);
    let signals = if file_count >= 2 {
        format!("cross-file x{file_count}")
    } else {
        "same-file repeat".to_string()
    };
    let mut row = group(
        "token",
        stable_hash(key),
        score,
        instances.len(),
        file_count,
        signals,
    );
    row.max_line_span = Some(max_line_span);
    row.token_count = Some(CLONE_WINDOW_TOKENS);
    groups.component(&row, "instances", instances.len() as f64, score);
    for member in instances {
        let mut member_row = instance(&row, member.file_path);
        member_row.start_line = Some(member.start_line);
        member_row.end_line = Some(member.end_line);
        member_row.snippet = Some(member.snippet);
        groups.instances.push(member_row);
    }
    groups.groups.push(row);
}

pub(super) fn declaration_only_instance(instance: &CloneInstance) -> bool {
    instance
        .snippet
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .all(|line| {
            line == "}"
                || line == "{"
                || line.starts_with("#[")
                || line.starts_with("pub(crate) struct ")
                || line.starts_with("pub struct ")
                || (line.ends_with(',') && line.contains(':') && !line.contains('('))
        })
}

#[cfg(test)]
mod tests;
