//! Metric limits: the rqlens standard applies to every project, strong
//! limits fail `check --fail-on limits`, and a limit set looser than in the
//! config's previous commit warns.
#[path = "support/project.rs"]
pub mod project;
use anyhow::Result;
use project::Project;
use serde_json::Value;

/// A library with one ten-line file, measured by the tools limits read.
fn measured(config: &str) -> Result<Project> {
    let body = (0..10)
        .map(|index| format!("pub fn f{index}() -> u8 {{\n    {index}\n}}\n"))
        .collect::<String>();
    let project = Project::library("limits-fixture", &body)?;
    project.config(config)?;
    Ok(project)
}

fn measure(project: &Project) -> Result<()> {
    for tool in ["hotspots", "clones", "locality"] {
        project.run(&["measure", tool])?;
    }
    Ok(())
}

/// `check --fail-on limits`: whether it passed, its report and its stderr.
fn check(project: &Project) -> Result<(bool, Value, String)> {
    let output = project.rqlens(&["check", "--fail-on", "limits"])?;
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(output.status.success(), report["passed"] == true);
    Ok((
        output.status.success(),
        report,
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn evaluation<'a>(report: &'a Value, limit: &str) -> &'a Value {
    report["metric_limits"]["evaluations"]
        .as_array()
        .and_then(|evaluations| evaluations.iter().find(|row| row["limit"] == limit))
        .unwrap_or(&Value::Null)
}

#[test]
fn a_strong_limit_fails_the_gate_and_unmeasured_limits_are_incomplete() -> Result<()> {
    let project = measured("[limits]\nmax_file_source_lines = 40\n")?;
    let (passed, report, _) = check(&project)?;
    assert!(!passed, "nothing measured yet");
    assert_eq!(
        evaluation(&report, "max_file_source_lines")["status"],
        "incomplete"
    );

    measure(&project)?;
    let (passed, report, stderr) = check(&project)?;
    assert!(passed, "{report:#}");
    let lines = evaluation(&report, "max_file_source_lines");
    assert_eq!(
        (lines["status"].as_str(), lines["observed"].as_f64()),
        (Some("passed"), Some(30.0))
    );
    assert_eq!(lines["configured"], 40.0);
    assert_eq!(
        evaluation(&report, "max_function_hotspot_score")["value"],
        70.0
    );
    assert!(!stderr.contains("softened"), "{stderr}");

    // Tightening below what the code measures fails the gate.
    project.config("[limits]\nmax_file_source_lines = 25\n")?;
    // Editing rqlens.toml changes the measured inputs.
    measure(&project)?;
    let (passed, report, stderr) = check(&project)?;
    assert!(!passed);
    assert_eq!(report["failed_policies"], serde_json::json!(["limits"]));
    assert!(
        stderr.contains(
            "limits: max_file_source_lines (strong, at most 25): files beyond it: 1; worst src/lib.rs at 30"
        ),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn softening_a_limit_warns_against_the_standard_and_the_previous_commit() -> Result<()> {
    let project = measured("[limits]\nmax_file_source_lines = 200\n")?;
    project.git(&["init", "-q"])?;
    project.git(&["add", "."])?;
    project.git(&["commit", "-qm", "initial"])?;
    project.config(
        "[limits]\nmax_file_source_lines = 400\nmax_function_cyclomatic_complexity = 25\n",
    )?;
    measure(&project)?;
    let (passed, report, stderr) = check(&project)?;
    assert!(passed, "softening warns but does not fail: {report:#}");
    assert_eq!(
        report["metric_limits"]["previous_commit"]["revision"],
        "HEAD"
    );
    for line in [
        "limits: max_file_source_lines softened to 400, looser than 200 at HEAD",
        "limits: max_function_cyclomatic_complexity softened to 25, looser than the standard 20 and 20 at HEAD",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in {stderr}");
    }
    let softened = report["metric_limits"]["softened"]
        .as_array()
        .map_or(0, Vec::len);
    assert_eq!(softened, 2);
    Ok(())
}
