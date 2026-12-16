//! Opt-in executed compatibility and resource profiles; separate from static risk.
use crate::{
    config::LensConfig,
    measurement::{InputSnapshot, Publication, Rows},
    schema::ProfileSummary,
    util::{lock_file, round2},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

mod compatibility;
mod resources;
mod rows;

pub(crate) fn run(config: &LensConfig, require_complete: bool) -> Result<PathBuf> {
    config.profiles.validate()?;
    ensure!(
        !config.profiles.compatibility.is_empty() || !config.profiles.resources.is_empty(),
        "configure at least one profiles.compatibility or profiles.resources entry"
    );
    fs::create_dir_all(&config.output_dir)?;
    let _lock = lock_file(&config.output_dir.join("rqlens"))?;
    let snapshot = InputSnapshot::capture(config);
    let compatibility: Vec<_> = config
        .profiles
        .compatibility
        .iter()
        .map(|profile| compatibility::measure(config, profile, &snapshot.toolchain))
        .collect();
    let resources: Vec<_> = config
        .profiles
        .resources
        .iter()
        .map(|profile| resources::measure(config, profile))
        .collect();
    let rows: Vec<_> = compatibility.iter().chain(&resources).collect();
    let reasons = incomplete(&rows, &snapshot.fingerprint);
    let failed = rows
        .iter()
        .filter(|row| {
            matches!(
                row["status"].as_str(),
                Some("failed" | "unavailable" | "timed-out")
            )
        })
        .count();
    let mut table = Rows::default();
    table.add(vec![summary(&compatibility, rows.len(), failed)]);
    rows::add(&compatibility, &resources, &mut table);
    let path = crate::measurement::publish(
        config,
        &snapshot,
        &[Publication::rows(
            "quality-profiles".into(),
            confidence_with_revision(config, &reasons),
            table,
        )],
    )?;
    ensure!(
        failed == 0,
        "{failed} quality profiles failed or were unavailable; evidence written to {}",
        path.display()
    );
    ensure!(
        !require_complete || reasons.is_empty(),
        "quality profile evidence is incomplete; written to {}",
        path.display()
    );
    Ok(path)
}

/// Why the profile set is incomplete: each incomplete profile, and an
/// incomplete input fingerprint.
fn incomplete(rows: &[&Value], fingerprint: &Value) -> Vec<String> {
    let profiles = rows
        .iter()
        .filter(|row| row["measurement_confidence"]["complete"] != true)
        .map(|row| {
            format!(
                "profile {} is incomplete; see its measurement_confidence",
                row["id"]
            )
        });
    let inputs = (fingerprint["complete"] != true)
        .then(|| "project input fingerprint is incomplete".to_string());
    profiles.chain(inputs).collect()
}

fn compiler_environment() -> BTreeMap<String, String> {
    [
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTUP_TOOLCHAIN",
        "CARGO_BUILD_TARGET",
    ]
    .into_iter()
    .filter_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| (key.to_string(), value))
    })
    .collect()
}

fn summary(rows: &[Value], profile_count: usize, failed: usize) -> ProfileSummary {
    let count = |test: fn(&Value) -> bool| rows.iter().filter(|row| test(row)).count();
    let declared = rows.len();
    let passed = count(|row| row["status"] == "passed");
    let tests_declared = count(|row| row["profile"]["operation"] == "test");
    let tests_passed =
        count(|row| row["profile"]["operation"] == "test" && row["status"] == "passed");
    ProfileSummary {
        profile_count: profile_count as u64,
        failed_or_unavailable: failed as u64,
        declared_compatibility: declared as u64,
        executed_compatibility: count(|row| row["executed"] == true) as u64,
        passed_compatibility: passed as u64,
        compilation_confirmed: count(|row| row["compilation_confirmed"] == true) as u64,
        test_profiles_declared: tests_declared as u64,
        test_profiles_passed: tests_passed as u64,
        pass_percent: (declared > 0).then(|| round2(100.0 * passed as f64 / declared as f64)),
        test_pass_percent: (tests_declared > 0)
            .then(|| round2(100.0 * tests_passed as f64 / tests_declared as f64)),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        host: crate::util::host_name(),
        compiler_environment: json!(compiler_environment()).to_string(),
    }
}

/// Profile-set confidence, with the Git revision adoption ages it by.
fn confidence_with_revision(config: &LensConfig, reasons: &[String]) -> Value {
    let mut confidence = confidence("declared_quality_profiles", reasons);
    if let Some(revision) = crate::command_runner::git_revision(&config.project_root) {
        confidence["observed_inputs"]["git_revision"] = json!(revision);
    }
    confidence
}

/// Ends a profile's Cargo arguments: its target, if it names one, and JSON
/// messages for the parser.
fn json_messages_for(target: Option<&String>, mut args: Vec<String>) -> Vec<String> {
    if let Some(target) = target {
        args.extend(["--target".into(), target.clone()]);
    }
    args.push("--message-format=json".into());
    args
}

fn confidence(scope: &str, reasons: &[String]) -> Value {
    crate::measurement::evidence_confidence(
        scope,
        &["declared_profile", "fresh_execution"],
        reasons,
        &[],
    )
}
