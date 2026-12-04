use super::previous::{compare, limits_from_toml};
use super::{Bound, Config, Observed, STANDARD, Status, Strength, find, judge, softenings};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

fn config(entries: &[(&str, f64)]) -> Config {
    Config(
        entries
            .iter()
            .map(|(id, value)| ((*id).to_string(), *value))
            .collect::<BTreeMap<_, _>>(),
    )
}

#[test]
fn the_standard_holds_the_agreed_limits() {
    let standard = |id| find(id).map(|limit| (limit.standard, limit.strength, limit.bound));
    use {Bound::*, Strength::*};
    assert_eq!(
        standard("max_function_hotspot_score"),
        Some((70.0, Strong, Max))
    );
    assert_eq!(
        standard("max_function_cyclomatic_complexity"),
        Some((20.0, Strong, Max))
    );
    assert_eq!(
        standard("max_function_cognitive_complexity"),
        Some((11.0, Strong, Max))
    );
    assert_eq!(
        standard("max_function_halstead_effort"),
        Some((100_000.0, Strong, Max))
    );
    assert_eq!(
        standard("soft_max_function_halstead_effort"),
        Some((50_000.0, Soft, Max))
    );
    assert_eq!(
        standard("max_file_source_lines"),
        Some((1000.0, Strong, Max))
    );
    assert_eq!(
        standard("soft_max_file_source_lines"),
        Some((600.0, Soft, Max))
    );
    assert_eq!(
        standard("max_duplication_percent"),
        Some((16.14, Strong, Max))
    );
    assert_eq!(standard("max_ast_clone_groups"), Some((0.0, Strong, Max)));
    assert_eq!(
        standard("min_mean_module_locality_score"),
        Some((97.0, Strong, Min))
    );
    assert_eq!(
        standard("soft_min_module_locality_score"),
        Some((97.0, Soft, Min))
    );
    assert_eq!(STANDARD.len(), 11);
}

#[test]
fn configured_limits_must_be_known_and_in_range() {
    assert!(
        config(&[("max_file_source_lines", 400.0)])
            .validate()
            .is_ok()
    );
    assert!(config(&[("max_lines", 400.0)]).validate().is_err());
    assert!(
        config(&[("max_file_source_lines", -1.0)])
            .validate()
            .is_err()
    );
    assert!(
        config(&[("max_duplication_percent", 101.0)])
            .validate()
            .is_err()
    );
    assert!(
        config(&[("min_mean_module_locality_score", f64::NAN)])
            .validate()
            .is_err()
    );
}

#[test]
fn softening_is_judged_against_the_standard_and_the_previous_commit() {
    let softened = |current: &Config, previous: Option<&Config>| {
        softenings(current, previous)
            .into_iter()
            .map(|softening| (softening.limit, softening.softer_than))
            .collect::<Vec<_>>()
    };
    // The standard itself, and tighter limits, are not softened.
    assert!(softened(&Config::default(), Some(&Config::default())).is_empty());
    let tight = config(&[
        ("max_file_source_lines", 400.0),
        ("min_mean_module_locality_score", 99.0),
    ]);
    assert!(softened(&tight, Some(&Config::default())).is_empty());
    // Looser than the standard, for a maximum and for a minimum.
    let loose = config(&[
        ("max_file_source_lines", 1200.0),
        ("min_mean_module_locality_score", 90.0),
    ]);
    assert_eq!(
        softened(&loose, None),
        [
            ("max_file_source_lines", vec!["standard"]),
            ("min_mean_module_locality_score", vec!["standard"]),
        ]
    );
    // Within the standard but looser than the previous commit.
    let relaxed = config(&[("max_file_source_lines", 500.0)]);
    assert_eq!(
        softened(&relaxed, Some(&tight)),
        [
            ("max_file_source_lines", vec!["previous-commit"]),
            ("min_mean_module_locality_score", vec!["previous-commit"]),
        ]
    );
    assert_eq!(
        softened(&loose, Some(&tight))[0],
        ("max_file_source_lines", vec!["standard", "previous-commit"])
    );
}

#[test]
fn subjects_beyond_a_limit_are_listed_worst_first() -> Result<()> {
    let files = find("max_file_source_lines").ok_or(anyhow::anyhow!("limit"))?;
    let observed = Observed::Each(vec![
        ("src/a.rs".into(), 1100.0),
        ("src/b.rs".into(), 100.0),
        ("src/c.rs".into(), 1300.0),
    ]);
    let evaluation = judge(files, &Config::default(), Ok((observed, None)));
    assert_eq!(evaluation.status, Status::Exceeded);
    assert_eq!(evaluation.observed, Some(1300.0));
    let subjects = evaluation
        .violations
        .iter()
        .map(|violation| violation.subject.as_str());
    assert_eq!(subjects.collect::<Vec<_>>(), ["src/c.rs", "src/a.rs"]);

    let locality = find("min_mean_module_locality_score").ok_or(anyhow::anyhow!("limit"))?;
    let low = judge(
        locality,
        &Config::default(),
        Ok((Observed::Project(Some(95.191)), None)),
    );
    assert_eq!((low.status, low.observed), (Status::Exceeded, Some(95.19)));
    let relaxed = config(&[("min_mean_module_locality_score", 95.0)]);
    let passed = judge(
        locality,
        &relaxed,
        Ok((Observed::Project(Some(95.191)), None)),
    );
    assert_eq!(
        (passed.status, passed.configured),
        (Status::Passed, Some(95.0))
    );
    let nothing = judge(
        locality,
        &Config::default(),
        Ok((Observed::Project(None), None)),
    );
    assert_eq!(nothing.status, Status::Incomplete);
    let missing = judge(
        locality,
        &Config::default(),
        Err("locality has not been measured".into()),
    );
    assert_eq!(missing.status, Status::Incomplete);
    assert_eq!(
        missing.reason.as_deref(),
        Some("locality has not been measured")
    );
    Ok(())
}

#[test]
fn previous_limits_are_read_from_the_config_text() -> Result<()> {
    let limits = limits_from_toml(
        "project_name = 'x'\n[limits]\nmax_file_source_lines = 500\nmax_duplication_percent = 10.5\nretired_limit = 3\n",
    )
    .map_err(anyhow::Error::msg)?;
    assert_eq!(
        limits,
        config(&[
            ("max_duplication_percent", 10.5),
            ("max_file_source_lines", 500.0)
        ])
    );
    assert_eq!(
        limits_from_toml("project_name = 'x'\n").map_err(anyhow::Error::msg)?,
        Config::default()
    );
    assert!(limits_from_toml("[limits\n").is_err());
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<()> {
    crate::command_runner::checked_output(
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(root),
        std::time::Duration::from_secs(10),
    )?;
    Ok(())
}

#[test]
fn limits_compare_with_the_configs_previous_commit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("rqlens.toml");
    assert!(
        compare(Some(&file)).limits.is_none(),
        "not a Git repository"
    );
    git(root.path(), &["init", "-q"])?;
    std::fs::write(&file, "[limits]\nmax_file_source_lines = 400\n")?;
    // Uncommitted: compared with HEAD, which does not exist yet.
    let unborn = compare(Some(&file));
    assert_eq!(
        unborn.reason.as_deref(),
        Some("no commit HEAD to compare with")
    );
    git(root.path(), &["add", "."])?;
    git(root.path(), &["commit", "-qm", "first"])?;
    // Committed and clean: compared with HEAD~1, which does not exist.
    assert_eq!(
        compare(Some(&file)).reason.as_deref(),
        Some("no commit HEAD~1 to compare with")
    );
    // Uncommitted change: compared with HEAD.
    std::fs::write(&file, "[limits]\nmax_file_source_lines = 500\n")?;
    let changed = compare(Some(&file));
    assert_eq!(changed.revision.as_deref(), Some("HEAD"));
    assert_eq!(
        changed.limits,
        Some(config(&[("max_file_source_lines", 400.0)]))
    );
    // Committed again: HEAD~1 holds the earlier limits.
    git(root.path(), &["commit", "-qam", "second"])?;
    let committed = compare(Some(&file));
    assert_eq!(committed.revision.as_deref(), Some("HEAD~1"));
    assert_eq!(
        committed.limits,
        Some(config(&[("max_file_source_lines", 400.0)]))
    );
    // A config new in this commit compares with the standard.
    let nested = root.path().join("app/rqlens.toml");
    std::fs::create_dir(root.path().join("app"))?;
    std::fs::write(&nested, "[limits]\nmax_file_source_lines = 450\n")?;
    assert_eq!(compare(Some(&nested)).limits, Some(Config::default()));
    Ok(())
}
