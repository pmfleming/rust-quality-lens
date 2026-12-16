use anyhow::Result;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::command_runner::{CommandOutcome, CommandStatus};
use crate::config::LensConfig;
use crate::facts::FileFacts;
use crate::util::resolve_project_path;

#[derive(Clone)]
pub(crate) struct TestStatus {
    pub(crate) status: String,
    pub(crate) duration: Option<f64>,
    pub(crate) stdout_tail: Option<String>,
    pub(crate) stderr_tail: Option<String>,
}

/// Correctness inputs known before any source facts: top-level test, bench
/// and example files, and the project's Cargo targets of those kinds.
pub(crate) fn correctness_candidates(config: &LensConfig) -> Vec<String> {
    let mut paths = Vec::new();
    for extra in ["tests", "benches", "examples"] {
        paths.extend(top_level_rust_files(&config.project_root.join(extra)));
    }
    paths.extend(cargo_target_paths(config));
    paths
}

/// The source roots, the test modules the source facts mount, and
/// `candidates` from [`correctness_candidates`], in that order.
pub(crate) fn correctness_paths(
    config: &LensConfig,
    candidates: &[String],
    source_facts: &[FileFacts],
) -> Vec<String> {
    let mut paths = config.source_roots.clone();
    paths.extend(source_facts.iter().flat_map(|fact| {
        fact.graph
            .module_files
            .iter()
            .filter(|module| module.test_code)
            .map(|module| module.path.clone())
    }));
    paths.extend(candidates.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    paths
}

fn top_level_rust_files(path: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "rs"))
        .map(|path| path.to_string_lossy().to_string())
        .collect()
}

fn cargo_target_paths(config: &LensConfig) -> Vec<String> {
    metadata_target_paths(config).unwrap_or_else(|| manifest_target_paths(config))
}

/// The workspace packages' executable, test, bench and example targets, from
/// the configuration's Cargo metadata, or from `cargo metadata --no-deps` when
/// loading could not read it.
fn metadata_target_paths(config: &LensConfig) -> Option<Vec<String>> {
    let read;
    let packages = match config.workspace_packages() {
        Some(packages) => packages,
        None => {
            read = no_deps_metadata(config)?;
            read["packages"].as_array().into_iter().flatten().collect()
        }
    };
    let project_root = config
        .project_root
        .canonicalize()
        .unwrap_or_else(|_| config.project_root.clone());
    Some(
        packages
            .into_iter()
            .filter(|package| {
                package["manifest_path"]
                    .as_str()
                    .and_then(|path| Path::new(path).parent())
                    .map(|root| root.canonicalize().unwrap_or_else(|_| root.to_path_buf()))
                    .is_some_and(|root| root.starts_with(&project_root))
            })
            .flat_map(|package| package["targets"].as_array().into_iter().flatten())
            .filter(|target| {
                target["kind"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .any(|kind| matches!(kind, "bin" | "test" | "bench" | "example"))
            })
            .filter_map(|target| target["src_path"].as_str().map(str::to_string))
            .collect(),
    )
}

fn no_deps_metadata(config: &LensConfig) -> Option<serde_json::Value> {
    let mut command = Command::new("cargo");
    command
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(&config.project_root);
    if config.identity_offline {
        command.arg("--offline");
    }
    let output = crate::command_runner::checked_output(
        &mut command,
        Duration::from_secs(config.verification.timeout_seconds),
    )
    .ok()?;
    serde_json::from_str(&output.stdout).ok()
}

fn manifest_target_paths(config: &LensConfig) -> Vec<String> {
    let cargo = config.project_root.join("Cargo.toml");
    let Ok(text) = std::fs::read_to_string(cargo) else {
        return Vec::new();
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return Vec::new();
    };
    ["bin", "test", "bench", "example"]
        .into_iter()
        .flat_map(|target| target_paths(&value, target, &config.project_root))
        .collect()
}

fn target_paths(value: &toml::Value, target: &str, project_root: &Path) -> Vec<String> {
    value
        .get(target)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("path").and_then(toml::Value::as_str))
        .map(|path| {
            resolve_project_path(PathBuf::from(path), project_root)
                .to_string_lossy()
                .to_string()
        })
        .collect()
}

/// Per-test statuses of an observation of the test suite
/// ([`crate::facts::RunContext::observe_tests`]), with the run's own under `__run__`.
pub(crate) fn test_statuses(outcome: &CommandOutcome) -> HashMap<String, TestStatus> {
    let mut statuses = parse_cargo_test_statuses(&outcome.stdout);
    let status = match outcome.status {
        CommandStatus::Passed if !outcome.completed() => "incomplete".to_string(),
        CommandStatus::Passed => run_status(true, &outcome.stdout, &outcome.stderr),
        CommandStatus::Failed => run_status(false, &outcome.stdout, &outcome.stderr),
        CommandStatus::Unavailable => "unavailable".to_string(),
        CommandStatus::TimedOut => "timed_out".to_string(),
    };
    statuses.insert(
        "__run__".to_string(),
        TestStatus {
            status,
            duration: Some(outcome.duration_ms as f64 / 1000.0),
            stdout_tail: Some(outcome.stdout_tail.clone()),
            stderr_tail: Some(outcome.stderr_tail.clone()),
        },
    );
    statuses
}

fn run_status(success: bool, stdout: &str, stderr: &str) -> String {
    let output = format!("{stdout}\n{stderr}");
    if success {
        "passed"
    } else if [
        "could not compile",
        "failed to run custom build command for",
        "build failed, waiting for other jobs to finish",
        "aborting due to previous error",
    ]
    .iter()
    .any(|indicator| output.contains(indicator))
    {
        "compile_failed"
    } else {
        "failed"
    }
    .to_string()
}

fn parse_cargo_test_statuses(stdout: &str) -> HashMap<String, TestStatus> {
    let Ok(running_re) =
        Regex::new(r#"\s*Running\s+(?:(?:unittests|tests?)\s+)?(.+?\.rs)(?:\s+\(|$)"#)
    else {
        return HashMap::new();
    };
    let Ok(status_re) = Regex::new(r"test\s+(.+?)\s+\.\.\.\s+(ok|FAILED|ignored)") else {
        return HashMap::new();
    };
    test_statuses_from_lines(stdout.lines(), &running_re, &status_re)
}

fn test_statuses_from_lines<'a>(
    lines: impl Iterator<Item = &'a str>,
    running_re: &Regex,
    status_re: &Regex,
) -> HashMap<String, TestStatus> {
    let mut current_path = None;
    let mut statuses = HashMap::new();
    for line in lines {
        if let Some(cap) = running_re.captures(line) {
            current_path = Some(cap[1].trim_matches('"').replace('\\', "/"));
        } else if let Some(cap) = status_re.captures(line.trim()) {
            record_test_status(&mut statuses, current_path.as_deref(), &cap[1], &cap[2]);
        }
    }
    statuses
}

fn record_test_status(
    statuses: &mut HashMap<String, TestStatus>,
    current_path: Option<&str>,
    name: &str,
    status: &str,
) {
    let record = TestStatus {
        status: test_status(status),
        duration: None,
        stdout_tail: None,
        stderr_tail: None,
    };
    // Cargo writes target headers to stderr: stdout alone cannot attribute a
    // repeated qualified name to a target. Never let the last result win.
    statuses
        .entry(name.to_string())
        .and_modify(|prior| prior.status = "unknown".into())
        .or_insert_with(|| record.clone());
    if let Some(path) = current_path {
        statuses.insert(format!("{path}::{name}"), record);
    }
}

fn test_status(status: &str) -> String {
    match status {
        "ok" => "passed",
        "FAILED" => "failed",
        "ignored" => "skipped",
        _ => "unknown",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        correctness_candidates, correctness_paths, parse_cargo_test_statuses, run_status,
        test_statuses,
    };
    use crate::config::LensConfig;
    use crate::facts::{FileFacts, ModuleFileFact};
    use crate::util::normalize_slashes;

    #[test]
    fn cargo_target_paths_are_read_from_toml_structure() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir_all(root.path().join("src"))?;
        std::fs::create_dir_all(root.path().join("tests/fixtures"))?;
        for file in [
            "src/lib.rs",
            "tests/smoke.rs",
            "tests/fixtures/not_a_target.rs",
        ] {
            std::fs::write(root.path().join(file), "")?;
        }
        std::fs::write(
            root.path().join("Cargo.toml"),
            r#"
[package]
name = "target-paths"
version = "0.1.0"

[package.metadata]
path = "not-a-rust-target.rs"

[[bin]]
name = "tool"
path = "src/bin/tool.rs"

[[test]]
name = "integration"
path = "tests/integration.rs"
"#,
        )?;
        let config = LensConfig::test_config("target-paths", root.path());
        let linked_test = root.path().join("test_support/unit.rs");
        let mut source_fact = FileFacts::test_fact("src/lib.rs", "lib");
        source_fact.graph.module_files.push(ModuleFileFact {
            module_key: "tests".to_string(),
            path: linked_test.to_string_lossy().to_string(),
            test_code: true,
            test_only: true,
            documentation_hidden: false,
            documentation_test_scope: false,
            documentation_scope_unknown: false,
            cfg: None,
        });
        let paths = correctness_paths(&config, &correctness_candidates(&config), &[source_fact]);
        assert!(
            paths
                .iter()
                .any(|path| path == &linked_test.to_string_lossy())
        );
        let normalized = paths.iter().map(normalize_slashes).collect::<Vec<_>>();
        for target in ["src/bin/tool.rs", "tests/integration.rs", "tests/smoke.rs"] {
            assert!(
                normalized.iter().any(|path| path.ends_with(target)),
                "{target}"
            );
        }
        for other in ["tests/fixtures", "not-a-rust-target.rs"] {
            assert!(
                !normalized.iter().any(|path| path.contains(other)),
                "{other}"
            );
        }
        // Where Cargo metadata cannot be read, the manifest's own target
        // tables name the same targets, and nothing else with a path.
        let manifest = super::manifest_target_paths(&config);
        let manifest = manifest.iter().map(normalize_slashes).collect::<Vec<_>>();
        let tool = root.path().join("src/bin/tool.rs");
        let integration = root.path().join("tests/integration.rs");
        assert_eq!(manifest, [tool, integration].map(normalize_slashes));
        Ok(())
    }

    #[test]
    fn configured_ignored_tests_are_executed_and_failures_remain_failures() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("src"))?;
        std::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname='ignored-fixture'\nversion='0.1.0'\n",
        )?;
        std::fs::write(
            root.path().join("src/lib.rs"),
            "#[test] #[ignore] fn gated() { assert!(false); }\n",
        )?;
        // The test run would write the lockfile, an input, into the tree.
        let locked = std::process::Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root.path())
            .status()?;
        anyhow::ensure!(locked.success(), "cargo generate-lockfile");
        let mut config = LensConfig::test_config("ignored", root.path());
        let run = |config: &LensConfig| {
            let snapshot = crate::measurement::InputSnapshot::capture(config);
            let context = crate::facts::RunContext::prepare(config, snapshot, &[])?;
            let store = crate::store::Store::open(&config.output_dir)?;
            store.scratch(|evidence| {
                let checkpoints = ["before", "after"];
                let observation =
                    context.observe_tests(config, evidence, "test", checkpoints, false)?;
                Ok(test_statuses(&observation.outcome))
            })
        };
        let default = run(&config)?;
        assert_eq!(default["gated"].status, "skipped");
        assert_eq!(default["__run__"].status, "passed");
        config.verification.include_ignored = true;
        let included = run(&config)?;
        assert_eq!(included["gated"].status, "failed");
        assert_eq!(included["__run__"].status, "failed");
        Ok(())
    }

    #[test]
    fn duplicate_test_names_cannot_overwrite_failed_evidence() {
        let results = parse_cargo_test_statuses(
            "test tests::same ... FAILED\ntest tests::same ... ok\ntest unique ... ok\n",
        );
        assert_eq!(results["tests::same"].status, "unknown");
        assert_eq!(results["unique"].status, "passed");
    }

    #[test]
    fn run_status_distinguishes_compilation_failure() {
        assert_eq!(run_status(true, "", ""), "passed");
        assert_eq!(
            run_status(false, "", "error: could not compile `demo`"),
            "compile_failed"
        );
        assert_eq!(
            run_status(false, "", "failed to run custom build command for `demo`"),
            "compile_failed"
        );
        assert_eq!(
            run_status(
                false,
                "",
                "warning: build failed, waiting for other jobs to finish"
            ),
            "compile_failed"
        );
        assert_eq!(run_status(false, "test failed", ""), "failed");
    }

    #[test]
    fn test_targets_from_configuration_metadata_match_a_no_deps_call() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let write = |path: &str, text: &str| -> anyhow::Result<()> {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap_or(root.path()))?;
            Ok(std::fs::write(path, text)?)
        };
        // Members listed against the order of their package ids.
        write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"zeta\", \"alpha\"]\n",
        )?;
        for name in ["zeta", "alpha"] {
            let manifest =
                format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
            write(&format!("{name}/Cargo.toml"), &manifest)?;
            write(&format!("{name}/src/main.rs"), "fn main() {}")?;
            write(&format!("{name}/tests/it.rs"), "")?;
        }
        write("rqlens.toml", "")?;
        let config = LensConfig::load(Some(root.path().join("rqlens.toml")))?;
        assert!(config.workspace_packages().is_some(), "metadata was read");
        let mut called = config.clone();
        called.cargo_metadata = None;
        let from_configuration = super::metadata_target_paths(&config);
        assert_eq!(from_configuration, super::metadata_target_paths(&called));
        let paths = from_configuration.unwrap_or_default();
        assert_eq!(paths.len(), 4, "{paths:?}");
        assert!(paths[0].contains("zeta"), "member order: {paths:?}");
        Ok(())
    }
}
