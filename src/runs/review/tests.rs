use super::VIEWS;
use crate::command_runner::CommandStatus;
use crate::runs::schema::VOCABULARY;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::collections::BTreeMap;

fn values(table: &str, column: &str) -> Option<&'static [&'static str]> {
    VOCABULARY
        .iter()
        .find(|(t, c, _)| *t == table && *c == column)
        .map(|(_, _, values)| *values)
}

/// Each alias a view's SQL introduces, mapped to its table.
fn aliases(sql: &str) -> Result<BTreeMap<&str, &str>> {
    let source = Regex::new(r"\b(?:FROM|JOIN) (\w+) (\w+)\b")?;
    let mut aliases = BTreeMap::new();
    for found in source.captures_iter(sql) {
        let (_, [table, alias]) = found.extract();
        let earlier = aliases.insert(alias, table);
        ensure!(
            earlier.is_none_or(|earlier| earlier == table),
            "alias {alias} names two tables"
        );
    }
    Ok(aliases)
}

/// Every `alias.column` a view's SQL compares with literals, and those
/// literals.
fn comparisons(sql: &str) -> Result<Vec<(&str, &str, Vec<&str>)>> {
    let compared = Regex::new(r"\b(\w+)\.(\w+) (?:=|<>|!=) '([^']*)'")?;
    let listed = Regex::new(r"\b(\w+)\.(\w+) IN \(([^)]*)\)")?;
    let literal = Regex::new(r"'([^']*)'")?;
    let any_comparison = Regex::new(r"(?:=|<>|!=) '")?;
    let mut comparisons = compared
        .captures_iter(sql)
        .map(|found| {
            let (_, [alias, column, value]) = found.extract();
            (alias, column, vec![value])
        })
        .collect::<Vec<_>>();
    ensure!(
        comparisons.len() == any_comparison.find_iter(sql).count(),
        "compares a literal with something other than alias.column"
    );
    comparisons.extend(listed.captures_iter(sql).map(|found| {
        let (_, [alias, column, list]) = found.extract();
        let items = literal
            .captures_iter(list)
            .map(|item| item.extract::<1>().1[0]);
        (alias, column, items.collect())
    }));
    Ok(comparisons)
}

/// Checks one view's literals against VOCABULARY; returns how many.
fn checked_literals(sql: &str) -> Result<usize> {
    let aliases = aliases(sql)?;
    let mut checked = 0;
    for (alias, column, compared_with) in comparisons(sql)? {
        let table = aliases
            .get(alias)
            .with_context(|| format!("unknown alias {alias}"))?;
        let known = values(table, column)
            .with_context(|| format!("{table}.{column} is missing from VOCABULARY"))?;
        if let Some(value) = compared_with.iter().find(|value| !known.contains(value)) {
            anyhow::bail!("{table}.{column} never holds '{value}'");
        }
        checked += compared_with.len();
    }
    Ok(checked)
}

/// The views compare free-text columns with literals; a misspelt or
/// renamed value would make them count nothing without any error.
#[test]
fn views_compare_columns_only_with_values_they_hold() -> Result<()> {
    let mut checked = 0;
    for view in VIEWS {
        checked += checked_literals(view.sql).with_context(|| view.name)?;
    }
    ensure!(checked > 0, "found no comparisons to check");
    Ok(())
}

#[test]
fn every_command_status_is_in_the_vocabulary() -> Result<()> {
    let known = values("run_command", "status").context("run_command.status")?;
    for status in [
        CommandStatus::Passed,
        CommandStatus::Failed,
        CommandStatus::Unavailable,
        CommandStatus::TimedOut,
    ] {
        ensure!(known.contains(&status.as_str()), "{status:?}");
    }
    Ok(())
}
