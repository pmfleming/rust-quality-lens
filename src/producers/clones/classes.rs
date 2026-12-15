//! The class of each clone member and group, and token-clone duplication
//! per class.
use std::collections::{BTreeSet, HashMap};

use super::Groups;
use crate::facts::{CodeClass, FileFacts};
use crate::schema::CloneClassSummary;
use crate::util::{normalize_slashes, round2};

/// File facts by normalized path; the first fact of a path wins.
pub(super) struct Files<'a>(HashMap<String, &'a FileFacts>);

impl<'a> Files<'a> {
    pub(super) fn new(facts: impl Iterator<Item = &'a FileFacts>) -> Self {
        let mut files = HashMap::new();
        for fact in facts {
            files.entry(normalize_slashes(&fact.path)).or_insert(fact);
        }
        Self(files)
    }

    /// The class of lines `start..=end` of `path`, or of the whole file
    /// without lines; project code when the file has no facts.
    fn class(&self, path: &str, lines: Option<(usize, usize)>) -> CodeClass {
        self.0
            .get(path)
            .map_or(CodeClass::Project, |fact| match lines {
                Some((start, end)) => fact.class_of_lines(start, end),
                None => fact.code_class,
            })
    }
}

/// Sets each member's class, and each group's: project code when any member
/// is, otherwise the strictest class among its members.
pub(super) fn mark(groups: &mut Groups, files: &Files<'_>) {
    let mut strictest = HashMap::<(String, String), CodeClass>::new();
    for member in &mut groups.instances {
        let lines = member.start_line.zip(member.end_line);
        let class = files.class(&member.path, lines);
        member.code_class = class.as_str().into();
        let group = strictest.entry((member.engine.clone(), member.hash.clone()));
        let group = group.or_insert(class);
        *group = (*group).min(class);
    }
    for group in &mut groups.groups {
        let key = (group.engine.clone(), group.hash.clone());
        let class = strictest.get(&key).copied().unwrap_or_default();
        group.code_class = class.as_str().into();
    }
}

/// Duplication per class: each duplicated line counts for the class of the
/// code it lies in, over that class's nonblank source lines.
pub(super) fn summaries(
    duplicated: &BTreeSet<(&str, usize)>,
    files: &Files<'_>,
    facts: &[FileFacts],
) -> Vec<CloneClassSummary> {
    CodeClass::ALL
        .into_iter()
        .map(|class| {
            let lines = duplicated
                .iter()
                .filter(|(path, line)| files.class(path, Some((*line, *line))) == class)
                .count();
            let source = facts
                .iter()
                .map(|fact| fact.nonblank_lines_of(class))
                .sum::<usize>();
            CloneClassSummary {
                code_class: class.as_str().into(),
                duplicated_line_count: lines,
                source_nonblank_line_count: source,
                duplication_percent: if source == 0 {
                    0.0
                } else {
                    round2(lines as f64 / source as f64 * 100.0)
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
