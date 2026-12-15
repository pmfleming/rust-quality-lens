use super::previous::{compare, limits_from_toml};
use super::{Bound, Config, Observed, Report, STANDARD, Status, Strength, find, judge, softenings};
use crate::facts::CodeClass::{self, ExternalTests, InlineTests, Project};
use anyhow::Result;
use std::path::Path;
use std::process::Command;

fn config(entries: &[(&str, f64)]) -> Config {
    let entries = entries.iter().map(|(id, value)| (Project, *id, *value));
    Config::of(&entries.collect::<Vec<_>>())
}

fn limit(id: &str) -> Result<&'static super::Limit> {
    find(id).ok_or_else(|| anyhow::anyhow!("no limit {id}"))
}

#[test]
fn the_standard_holds_the_agreed_limits() {
    let standard = |id| find(id).map(|limit| (limit.standard, limit.strength, limit.bound));
    use {
        Bound::{Max, Min},
        Strength::{Soft, Strong},
    };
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

/// Inline tests block at 1.5 times the per-function standards, external
/// tests never; file size blocks every class; project-wide limits only
/// block project code; soft limits are the same for every class.
#[test]
fn test_classes_have_their_own_standards() {
    let scale = |id| find(id).map(|limit| CodeClass::ALL.map(|class| limit.standard_for(class)));
    let expected = [
        (
            "max_function_hotspot_score",
            [Some(70.0), Some(105.0), None],
        ),
        (
            "max_function_cyclomatic_complexity",
            [Some(20.0), Some(30.0), None],
        ),
        (
            "max_function_cognitive_complexity",
            [Some(11.0), Some(16.0), None],
        ),
        (
            "max_function_halstead_effort",
            [Some(100_000.0), Some(150_000.0), None],
        ),
        ("soft_max_function_halstead_effort", [Some(50_000.0); 3]),
        ("max_file_source_lines", [Some(1000.0); 3]),
        ("soft_max_file_source_lines", [Some(600.0); 3]),
        ("max_duplication_percent", [Some(16.14), None, None]),
        ("max_ast_clone_groups", [Some(0.0), None, None]),
        ("min_mean_module_locality_score", [Some(97.0), None, None]),
        ("soft_min_module_locality_score", [Some(97.0); 3]),
    ];
    for (id, classes) in expected {
        assert_eq!(scale(id), Some(classes), "{id}");
    }
}

#[test]
fn configured_limits_must_be_known_and_in_range() -> Result<()> {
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
    // Each test class takes the same keys in its own table.
    let parsed: Config = toml::from_str(
        "max_file_source_lines = 800\n[inline_tests]\nmax_function_cognitive_complexity = 11\n[external_tests]\nmax_function_cognitive_complexity = 20\n",
    )?;
    parsed.validate()?;
    assert_eq!(
        CodeClass::ALL.map(|class| parsed.configured(class, "max_function_cognitive_complexity")),
        [None, Some(11.0), Some(20.0)]
    );
    assert_eq!(
        parsed.configured(Project, "max_file_source_lines"),
        Some(800.0)
    );
    let error = |text: &str| {
        let parsed = toml::from_str::<Config>(text).map_err(|error| error.to_string());
        parsed.and_then(|config| config.validate().map_err(|error| error.to_string()))
    };
    let unknown_table = error("[unit_tests]\nmax_file_source_lines = 1\n");
    assert!(
        unknown_table.is_err_and(|error| error.contains("unknown table limits.unit_tests")),
        "an unknown class is rejected"
    );
    let unknown_key = error("[inline_tests]\nmax_lines = 1\n");
    assert!(
        unknown_key.is_err_and(|error| error.contains("limits.inline_tests.max_lines")),
        "an unknown limit in a class table is rejected"
    );
    let out_of_range = error("[external_tests]\nmax_duplication_percent = 101\n");
    assert!(out_of_range.is_err());
    assert!(error("max_file_source_lines = 'many'\n").is_err());
    Ok(())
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

/// Each class is compared with its own standard: a test class made as
/// strict as project code is not softened, one looser than its standard is,
/// and a class that stops failing a gate is looser than before.
#[test]
fn softening_is_judged_per_class() {
    let cognitive = "max_function_cognitive_complexity";
    let classes = |current: &Config, previous: Option<&Config>| {
        softenings(current, previous)
            .into_iter()
            .map(|softening| (softening.class, softening.value, softening.softer_than))
            .collect::<Vec<_>>()
    };
    let strict = Config::of(&[
        (InlineTests, cognitive, 11.0),
        (ExternalTests, cognitive, 11.0),
    ]);
    assert!(classes(&strict, Some(&Config::default())).is_empty());
    let looser = Config::of(&[(InlineTests, cognitive, 20.0)]);
    assert_eq!(
        classes(&looser, None),
        [(InlineTests, Some(20.0), vec!["standard"])]
    );
    // Dropping the values returns inline tests to 16 and external tests to
    // never blocking: both looser than before.
    assert_eq!(
        classes(&Config::default(), Some(&strict)),
        [
            (InlineTests, Some(16.0), vec!["previous-commit"]),
            (ExternalTests, None, vec!["previous-commit"]),
        ]
    );
}

#[test]
fn subjects_beyond_a_limit_are_listed_worst_first() -> Result<()> {
    let files = limit("max_file_source_lines")?;
    let observed = Observed::Each(vec![
        ("src/a.rs".into(), 1100.0),
        ("src/b.rs".into(), 100.0),
        ("src/c.rs".into(), 1300.0),
    ]);
    let evaluation = judge(files, Project, &Config::default(), Ok((observed, None)));
    assert_eq!(evaluation.status, Status::Exceeded);
    assert_eq!(evaluation.observed, Some(1300.0));
    let subjects = evaluation
        .violations
        .iter()
        .map(|violation| violation.subject.as_str());
    assert_eq!(subjects.collect::<Vec<_>>(), ["src/c.rs", "src/a.rs"]);
    Ok(())
}

#[test]
fn project_wide_limits_judge_one_value_per_class() -> Result<()> {
    let locality = limit("min_mean_module_locality_score")?;
    let project = |value| Ok((Observed::Project(value), None));
    let low = judge(locality, Project, &Config::default(), project(Some(95.191)));
    assert_eq!((low.status, low.observed), (Status::Exceeded, Some(95.19)));
    let relaxed = config(&[("min_mean_module_locality_score", 95.0)]);
    let passed = judge(locality, Project, &relaxed, project(Some(95.191)));
    assert_eq!(
        (passed.status, passed.configured),
        (Status::Passed, Some(95.0))
    );
    let nothing = judge(locality, Project, &Config::default(), project(None));
    assert_eq!(nothing.status, Status::Incomplete);
    // A project without inline tests has nothing to judge there.
    let no_tests = judge(locality, InlineTests, &Config::default(), project(None));
    assert_eq!(no_tests.status, Status::Passed);
    let missing = judge(
        locality,
        Project,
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

/// Cognitive complexity 12 and 17: project code blocks on both, inline tests
/// warn on both and block on 17 (above 16), external tests only warn.
#[test]
fn each_class_blocks_and_warns_at_its_own_values() -> Result<()> {
    let cognitive = limit("max_function_cognitive_complexity")?;
    let functions = || {
        let values = vec![("src/a.rs:1 a".into(), 12.0), ("src/a.rs:9 b".into(), 17.0)];
        Ok((Observed::Each(values), None))
    };
    let judged = |class, config: &Config| {
        let evaluation = judge(cognitive, class, config, functions());
        let blocks = evaluation.violations.iter().map(|row| row.blocks);
        (
            evaluation.warning_value,
            evaluation.blocking_value,
            blocks.collect::<Vec<_>>(),
        )
    };
    let standard = Config::default();
    assert_eq!(
        judged(Project, &standard),
        (11.0, Some(11.0), vec![true, true])
    );
    assert_eq!(
        judged(InlineTests, &standard),
        (11.0, Some(16.0), vec![true, false])
    );
    assert_eq!(
        judged(ExternalTests, &standard),
        (11.0, None, vec![false, false])
    );
    // A project may hold external tests to project code's value.
    let strict = Config::of(&[(ExternalTests, cognitive.id, 11.0)]);
    assert_eq!(
        judged(ExternalTests, &strict),
        (11.0, Some(11.0), vec![true, true])
    );

    // File size blocks in an external test file too.
    let lines = limit("max_file_source_lines")?;
    let big = Observed::Each(vec![("tests/big.rs".into(), 1200.0)]);
    let file = judge(lines, ExternalTests, &standard, Ok((big, None)));
    assert!(file.blocks(), "{file:?}");
    Ok(())
}

/// The report separates what fails a gate from what only warns, and its
/// lines name the class each limit judged.
#[test]
fn the_report_names_the_class_and_separates_blocking_from_warning() -> Result<()> {
    let cognitive = limit("max_function_cognitive_complexity")?;
    let functions = |values: &[(&str, f64)]| {
        let values = values
            .iter()
            .map(|(name, value)| (name.to_string(), *value));
        Ok((Observed::Each(values.collect()), None))
    };
    let standard = Config::default();
    let evaluations = vec![
        judge(cognitive, Project, &standard, functions(&[("p", 9.0)])),
        judge(
            cognitive,
            InlineTests,
            &standard,
            functions(&[("i", 12.0), ("j", 18.0)]),
        ),
        judge(
            cognitive,
            ExternalTests,
            &standard,
            functions(&[("e", 40.0)]),
        ),
    ];
    let report = Report::new(evaluations, Vec::new(), Default::default());
    assert!(report.failed(), "inline tests above 16 block");
    let summary = |rows: &[super::Summary]| {
        let rows = rows.iter().map(|row| (row.class, row.count));
        rows.collect::<Vec<_>>()
    };
    assert_eq!(summary(&report.blocking), [(InlineTests, 1)]);
    assert_eq!(
        summary(&report.warning),
        [(InlineTests, 1), (ExternalTests, 1)]
    );
    assert_eq!(
        report.warnings(),
        [
            "limits: max_function_cognitive_complexity (inline tests, warns above 11, blocks above 16): functions beyond it: 2, 1 of them blocking; worst j at 18",
            "limits: max_function_cognitive_complexity (external tests, warns above 11, never blocks): functions beyond it: 1; worst e at 40",
        ]
    );
    Ok(())
}

#[test]
fn previous_limits_are_read_from_the_config_text() -> Result<()> {
    let limits = limits_from_toml(
        "project_name = 'x'\n[limits]\nmax_file_source_lines = 500\nmax_duplication_percent = 10.5\nretired_limit = 3\n[limits.inline_tests]\nmax_function_cognitive_complexity = 12\n[limits.retired_class]\nx = 1\n",
    )
    .map_err(anyhow::Error::msg)?;
    assert_eq!(
        limits,
        Config::of(&[
            (Project, "max_duplication_percent", 10.5),
            (Project, "max_file_source_lines", 500.0),
            (InlineTests, "max_function_cognitive_complexity", 12.0),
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
