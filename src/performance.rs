use anyhow::{Context, Result, ensure};

use serde_json::{Value, json};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus, run};
use crate::config::LensConfig;
use crate::measurement::{Publication, Rows};
use crate::schema::{Benchmark, BenchmarkRun};
use crate::util::normalize_slashes;

pub(crate) fn run_benchmarks(config: &LensConfig, no_run: bool) -> Result<PathBuf> {
    let target = cargo_target_directory(config)?;
    let snapshot = crate::measurement::InputSnapshot::capture(config);
    let (criterion_root, command) = execute_benchmarks(config, &target, no_run)?;
    let (records, read_errors) = criterion_records(&criterion_root);
    let mut confidence = benchmark_confidence(no_run, command.as_ref(), records.len(), read_errors);
    if let Some(revision) = crate::adoption::git_revision(&config.project_root) {
        confidence["observed_inputs"]["git_revision"] = json!(revision);
    }
    let run = BenchmarkRun {
        executed: !no_run,
        command_status: command
            .as_ref()
            .and_then(|outcome| serde_json::to_value(outcome.status).ok())
            .and_then(|status| status.as_str().map(String::from)),
        benchmark_count: records.len() as u64,
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        host: hostname::get()
            .ok()
            .map(|host| host.to_string_lossy().into_owned()),
    };
    let mut rows = Rows::default();
    rows.add(vec![run]).add(records);
    crate::measurement::publish(
        config,
        &snapshot,
        &[Publication::rows("performance".into(), confidence, rows)],
    )
}

fn benchmark_confidence(
    no_run: bool,
    command: Option<&CommandOutcome>,
    count: usize,
    mut errors: Vec<String>,
) -> Value {
    let command_passed = command.is_some_and(|outcome| outcome.status == CommandStatus::Passed);
    if !no_run && !command_passed {
        errors.push("cargo bench did not complete successfully".into());
    }
    let mut missing = Vec::new();
    if count == 0 {
        missing.push("no Criterion estimates were found");
    }
    let complete = !no_run && command_passed && missing.is_empty() && errors.is_empty();
    json!({
        "complete": complete, "partial": !complete, "confidence_scope": "criterion_benchmark_execution",
        "required_inputs": ["cargo_bench", "criterion_estimates"],
        "observed_inputs": {"benchmark_count": count, "command_executed": !no_run},
        "missing_input": missing,
        "stale_input": if no_run { vec!["benchmark execution time is unknown because --no-run reused existing estimates"] } else { Vec::<&str>::new() },
        "unsupported_pattern": errors,
    })
}

fn execute_benchmarks(
    config: &LensConfig,
    target: &Path,
    no_run: bool,
) -> Result<(PathBuf, Option<CommandOutcome>)> {
    if no_run {
        return Ok((target.join("criterion"), None));
    }
    // Criterion honors CRITERION_HOME. A fresh directory prevents removed or
    // skipped benchmarks from being certified by an unrelated successful run.
    let runs = target.join("rqlens-bench-runs");
    fs::create_dir_all(&runs)?;
    let criterion_root = tempfile::tempdir_in(runs)?.keep();
    let arguments = config.verification.cargo_arguments("bench", false, false);
    let mut request = CommandRequest::new("cargo", &arguments, &config.project_root);
    request.timeout = Duration::from_secs(config.verification.timeout_seconds);
    request.environment.insert(
        "CRITERION_HOME".to_string(),
        criterion_root.to_string_lossy().into_owned(),
    );
    Ok((criterion_root, Some(run(request))))
}

fn cargo_target_directory(config: &LensConfig) -> Result<PathBuf> {
    config
        .cargo_metadata
        .as_ref()
        .and_then(|metadata| metadata["target_directory"].as_str())
        .map(PathBuf::from)
        .context("Cargo metadata is missing target_directory")
}

fn criterion_records(root: &Path) -> (Vec<Benchmark>, Vec<String>) {
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for entry in WalkDir::new(root) {
        match entry {
            Ok(entry) if normalize_slashes(entry.path()).ends_with("/new/estimates.json") => {
                match criterion_record(root, entry.path()) {
                    Ok(record) => rows.push(record),
                    Err(error) => errors.push(format!("{}: {error:#}", entry.path().display())),
                }
            }
            Ok(_) => {}
            Err(error) => errors.push(error.to_string()),
        }
    }
    rows.sort_by(|left, right| left.id.cmp(&right.id));
    (rows, errors)
}

fn criterion_record(root: &Path, path: &Path) -> Result<Benchmark> {
    let estimates: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    let estimate_data = if estimates["slope"]["point_estimate"].is_number() {
        &estimates["slope"]
    } else {
        &estimates["mean"]
    };
    let estimate = estimate_data["point_estimate"]
        .as_f64()
        .context("missing Criterion point estimate")?;
    ensure!(
        estimate.is_finite() && estimate > 0.0,
        "benchmark estimate must be a positive finite number"
    );
    let sample = path
        .parent()
        .map(|parent| parent.join("sample.json"))
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let samples = sample
        .as_ref()
        .and_then(|sample| sample["times"].as_array())
        .map(|times| times.len() as u64);
    let benchmark_dir = path
        .parent()
        .and_then(Path::parent)
        .context("invalid Criterion path")?;
    let id = normalize_slashes(benchmark_dir.strip_prefix(root)?);
    ensure!(!id.trim().is_empty(), "benchmark requires a nonempty ID");
    let interval = &estimate_data["confidence_interval"];
    Ok(Benchmark {
        id,
        estimate_nanoseconds: estimate,
        engine: "criterion".into(),
        source: normalize_slashes(path),
        samples,
        confidence_level: interval["confidence_level"].as_f64(),
        lower_bound: interval["lower_bound"].as_f64(),
        upper_bound: interval["upper_bound"].as_f64(),
    })
}

#[cfg(test)]
mod tests {
    use super::{benchmark_confidence, run_benchmarks};
    use crate::schema::{Artifact, Benchmark, BenchmarkRun};
    use crate::store::Store;

    fn stored(
        config: &crate::config::LensConfig,
    ) -> anyhow::Result<(bool, Vec<BenchmarkRun>, Vec<Benchmark>)> {
        let store = Store::open(&config.output_dir)?;
        let complete = store
            .rows::<Artifact>("performance")?
            .first()
            .is_some_and(|artifact| artifact.complete);
        Ok((
            complete,
            store.rows("performance")?,
            store.rows("performance")?,
        ))
    }

    #[test]
    fn benchmark_confidence_requires_execution_and_estimates() {
        assert_eq!(
            benchmark_confidence(false, None, 1, Vec::new())["complete"],
            false
        );
        assert_eq!(
            benchmark_confidence(true, None, 1, Vec::new())["complete"],
            false
        );
        assert_eq!(
            benchmark_confidence(false, None, 0, Vec::new())["complete"],
            false
        );
    }

    fn benchmark_project(
        manifest: &str,
        extra_files: &[(&str, &str)],
    ) -> anyhow::Result<(tempfile::TempDir, crate::config::LensConfig)> {
        let root = tempfile::tempdir()?;
        for (name, contents) in [
            ("src/lib.rs", "pub fn value() {}"),
            ("Cargo.toml", manifest),
            ("rqlens.toml", "source_roots = [\"src\"]\n"),
        ]
        .into_iter()
        .chain(extra_files.iter().copied())
        {
            let path = root.path().join(name);
            std::fs::create_dir_all(
                path.parent()
                    .ok_or_else(|| anyhow::anyhow!("missing fixture parent"))?,
            )?;
            std::fs::write(path, contents)?;
        }
        let config = crate::config::LensConfig::load(Some(root.path().join("rqlens.toml")))?;
        Ok((root, config))
    }

    #[test]
    fn benchmark_runs_ignore_old_estimates_and_honor_cargo_target_directory() -> anyhow::Result<()>
    {
        let (root, config) = benchmark_project(
            "[package]\nname = \"bench-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            &[(
                ".cargo/config.toml",
                "[build]\ntarget-dir = \"custom-target\"\n",
            )],
        )?;
        let target = super::cargo_target_directory(&config)?;
        // Cargo environment overrides are respected too; do not mutate them in tests.
        if std::env::var_os("CARGO_TARGET_DIR").is_none() {
            assert_eq!(target, root.path().join("custom-target"));
        }
        let old = target.join("criterion/removed/new/estimates.json");
        std::fs::create_dir_all(
            old.parent()
                .ok_or_else(|| anyhow::anyhow!("missing parent"))?,
        )?;
        std::fs::write(old, r#"{"mean":{"point_estimate":123}}"#)?;
        run_benchmarks(&config, true)?;
        let (complete, _, records) = stored(&config)?;
        assert!(!complete);
        assert_eq!(records[0].id, "removed");
        run_benchmarks(&config, false)?;
        let (complete, runs, records) = stored(&config)?;
        assert_eq!(runs[0].command_status.as_deref(), Some("passed"));
        assert!(!complete);
        assert!(records.is_empty());
        Ok(())
    }

    #[test]
    fn criterion_parse_failures_are_retained_without_dropping_valid_records() -> anyhow::Result<()>
    {
        let root = tempfile::tempdir()?;
        for (name, text) in [
            ("good", r#"{"mean":{"point_estimate":0.001}}"#),
            ("bad", "{broken"),
            ("zero", r#"{"mean":{"point_estimate":0}}"#),
        ] {
            let directory = root.path().join(name).join("new");
            std::fs::create_dir_all(&directory)?;
            std::fs::write(directory.join("estimates.json"), text)?;
        }
        let (records, errors) = super::criterion_records(root.path());
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].estimate_nanoseconds, 0.001);
        assert_eq!(errors.len(), 2);
        Ok(())
    }

    #[test]
    fn benchmark_execution_writes_into_its_isolated_directory() -> anyhow::Result<()> {
        let (_root, config) = benchmark_project(
            "[package]\nname = \"criterion-protocol-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[[bench]]\nname = \"probe\"\npath = \"probe.rs\"\nharness = false\n",
            &[(
                "probe.rs",
                r#"
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::path::PathBuf::from(std::env::var_os("CRITERION_HOME").ok_or("missing CRITERION_HOME")?);
    let directory = home.join("probe/new");
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("estimates.json"), "{\"mean\":{\"point_estimate\":42.0}}")?;
    Ok(())
}
"#,
            )],
        )?;
        run_benchmarks(&config, false)?;
        let (complete, _, records) = stored(&config)?;
        assert!(complete);
        assert_eq!(records[0].id, "probe");
        let source = &records[0].source;
        assert!(std::path::Path::new(source).is_file());
        assert!(source.contains("rqlens-bench-runs"));
        Ok(())
    }
}
