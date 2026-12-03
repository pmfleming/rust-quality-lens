//! Token-window clones: normalized 50-token windows repeated across function
//! bodies, coalesced into groups.
use super::{
    CLONE_WINDOW_TOKENS, CloneInstance, Groups, MIN_CLONE_LINE_SPAN, group, instance,
    non_overlapping_clone_instances, snippet_for_range,
};
use crate::facts::FileFacts;
use crate::measurement::source_scan_confidence_with_errors;
use crate::util::{normalize_slashes, round2, stable_hash};
use anyhow::Result;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;

pub(super) fn token_clone_rows(
    groups: &mut Groups,
    files: &[std::path::PathBuf],
    facts: &[FileFacts],
) -> Result<serde_json::Value> {
    let token_re = Regex::new(
        r"[A-Za-z_][A-Za-z0-9_]*|\d+|::|->|=>|==|!=|<=|>=|&&|\|\||[{}\(\)\[\];,.:+\-*/%&|^!<>=?]",
    )?;
    let function_ranges = function_ranges_by_path(facts);
    let (windows, read_errors) = collect_clone_windows(files, &token_re, &function_ranges);
    for (key, instances) in coalesce_clone_groups(windows) {
        token_clone_row(groups, &key, instances);
    }
    Ok(source_scan_confidence_with_errors(files, read_errors))
}

pub(super) fn function_ranges_by_path(facts: &[FileFacts]) -> HashMap<String, Vec<(usize, usize)>> {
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

pub(super) fn collect_clone_windows(
    files: &[std::path::PathBuf],
    token_re: &Regex,
    function_ranges: &HashMap<String, Vec<(usize, usize)>>,
) -> (HashMap<String, Vec<CloneInstance>>, Vec<String>) {
    let mut windows = HashMap::new();
    let mut read_errors = Vec::new();
    for path in files {
        let normalized_path = normalize_slashes(path);
        match fs::read_to_string(path) {
            Ok(text) => add_file_windows(
                &mut windows,
                path,
                &text,
                token_re,
                function_ranges
                    .get(&normalized_path)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ),
            Err(error) => read_errors.push(format!("{normalized_path}: {error}")),
        }
    }
    (windows, read_errors)
}

pub(super) fn add_file_windows(
    windows: &mut HashMap<String, Vec<CloneInstance>>,
    path: &std::path::Path,
    text: &str,
    token_re: &Regex,
    function_ranges: &[(usize, usize)],
) {
    let lines = text.lines().collect::<Vec<_>>();
    let tokens = normalized_tokens(&lines, token_re);
    for window in tokens.array_windows::<CLONE_WINDOW_TOKENS>() {
        let Some((key, start_line, end_line)) = clone_window(window) else {
            continue;
        };
        if !function_ranges
            .iter()
            .any(|(function_start, function_end)| {
                *function_start <= start_line && end_line <= *function_end
            })
        {
            continue;
        }
        windows.entry(key).or_default().push(CloneInstance {
            file_path: normalize_slashes(path),
            start_line,
            end_line,
            snippet: lines[start_line - 1..end_line.min(lines.len())].join("\n"),
        });
    }
}

pub(super) fn normalized_tokens(lines: &[&str], token_re: &Regex) -> Vec<(String, usize)> {
    lines
        .iter()
        .enumerate()
        .flat_map(|(line, text)| {
            token_re
                .find_iter(text)
                .map(move |token| (normalize_token(token.as_str()), line + 1))
        })
        .collect()
}

pub(super) fn normalize_token(token: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "fn", "let", "pub", "struct", "enum", "impl", "if", "match", "for", "while", "loop", "use",
        "mod", "return", "Self", "self",
    ];
    let is_identifier = token
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_');
    if is_identifier && !KEYWORDS.contains(&token) {
        "ID".to_string()
    } else if token.chars().all(|character| character.is_ascii_digit()) {
        "LIT".to_string()
    } else {
        token.to_string()
    }
}

pub(super) fn clone_window(window: &[(String, usize)]) -> Option<(String, usize, usize)> {
    let (first, last) = (window.first()?, window.last()?);
    let (start_line, end_line) = (first.1, last.1);
    (end_line.saturating_sub(start_line) + 1 >= 3).then(|| {
        let key = window
            .iter()
            .map(|(token, _)| token.as_str())
            .collect::<Vec<_>>()
            .join("|");
        (key, start_line, end_line)
    })
}

pub(super) fn coalesce_clone_groups(
    windows: HashMap<String, Vec<CloneInstance>>,
) -> Vec<(String, Vec<CloneInstance>)> {
    let mut groups: Vec<(String, Vec<CloneInstance>)> = Vec::new();
    let mut windows = windows.into_iter().collect::<Vec<_>>();
    windows.sort_by(|left, right| left.0.cmp(&right.0));
    for (key, instances) in windows {
        let instances = non_overlapping_clone_instances(instances);
        if instances.len() < 2 {
            continue;
        }
        if let Some((_, existing)) = groups
            .iter_mut()
            .find(|(_, existing)| clone_groups_overlap(existing, &instances))
        {
            merge_clone_instances(existing, instances);
        } else {
            groups.push((key, instances));
        }
    }
    groups
}

pub(super) fn clone_groups_overlap(left: &[CloneInstance], right: &[CloneInstance]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.file_path == right.file_path
                && left.start_line <= right.end_line.saturating_add(1)
                && right.start_line <= left.end_line.saturating_add(1)
        })
}

pub(super) fn merge_clone_instances(existing: &mut [CloneInstance], incoming: Vec<CloneInstance>) {
    for (existing, incoming) in existing.iter_mut().zip(incoming) {
        existing.start_line = existing.start_line.min(incoming.start_line);
        existing.end_line = existing.end_line.max(incoming.end_line);
        existing.snippet =
            snippet_for_range(&existing.file_path, existing.start_line, existing.end_line);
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
    let file_count = instances
        .iter()
        .map(|instance| &instance.file_path)
        .collect::<HashSet<_>>()
        .len();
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
