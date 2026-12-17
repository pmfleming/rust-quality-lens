//! Metric limits: the rqlens standard applies to every project, strong
//! limits fail `check --fail-on limits`, a limit set looser than in the
//! config's previous commit warns, and test code is judged separately.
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
    class_evaluation(report, limit, "project")
}

fn class_evaluation<'a>(report: &'a Value, limit: &str, class: &str) -> &'a Value {
    let evaluations = report["metric_limits"]["evaluations"].as_array();
    evaluations
        .and_then(|rows| {
            let mut rows = rows.iter();
            rows.find(|row| row["limit"] == limit && row["class"] == class)
        })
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
            "limits: max_file_source_lines (project code, strong, at most 25): files beyond it: 1; worst src/lib.rs at 30"
        ),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn softening_a_limit_warns_against_the_standard_and_the_previous_commit() -> Result<()> {
    let project = measured("[limits]\nmax_file_source_lines = 200\n")?;
    project.commit_all("initial")?;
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
        "limits: max_file_source_lines (project code) softened to 400, looser than 200 at HEAD",
        "limits: max_function_cyclomatic_complexity (project code) softened to 25, looser than the standard 20 and 20 at HEAD",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in {stderr}");
    }
    let softened = report["metric_limits"]["softened"]
        .as_array()
        .map_or(0, Vec::len);
    assert_eq!(softened, 2);
    Ok(())
}

/// Cognitive complexity 12: above project code's 11, within inline tests' 16.
const DEEP: &str = "    fn deep(x: u8) -> u8 {\n        if x > 0 {\n            if x > 1 {\n                if x > 2 {\n                    if x > 3 {\n                        return 4;\n                    }\n                }\n            }\n        }\n        if x == 9 {\n            return 9;\n        }\n        if x == 8 {\n            return 8;\n        }\n        0\n    }\n";

/// The library with `deep` in an inline test module.
fn with_inline_test(config: &str) -> Result<Project> {
    let project = measured(config)?;
    let source = project.read("src/lib.rs")?;
    project.write(
        "src/lib.rs",
        &format!("{source}#[cfg(test)]\nmod tests {{\n{DEEP}}}\n"),
    )?;
    Ok(project)
}

#[test]
fn inline_tests_warn_above_the_standard_and_block_at_their_own_value() -> Result<()> {
    let project = with_inline_test("")?;
    measure(&project)?;
    let (passed, report, stderr) = check(&project)?;
    assert!(
        passed,
        "inline tests within 1.5 times the standard only warn: {report:#}"
    );
    let cognitive = "max_function_cognitive_complexity";
    assert_eq!(evaluation(&report, cognitive)["status"], "passed");
    let inline = class_evaluation(&report, cognitive, "inline_tests");
    assert_eq!(
        (
            inline["status"].as_str(),
            inline["warning_value"].as_f64(),
            inline["blocking_value"].as_f64(),
            inline["blocking"].as_u64()
        ),
        (Some("exceeded"), Some(11.0), Some(16.0), Some(0))
    );
    assert!(
        stderr.contains("limits: max_function_cognitive_complexity (inline tests, warns above 11, blocks above 16): functions beyond it: 1; worst src/lib.rs:33 tests::deep at 12"),
        "{stderr}"
    );
    assert_eq!(report["metric_limits"]["blocking"], serde_json::json!([]));
    assert_eq!(
        report["metric_limits"]["warning"][0]["class"],
        "inline_tests"
    );

    // Holding inline tests to project code's value makes the function block.
    project.git(&["init", "-q"])?;
    project.config("[limits.inline_tests]\nmax_function_cognitive_complexity = 11\n")?;
    project.git(&["add", "."])?;
    project.git(&["commit", "-qm", "strict"])?;
    measure(&project)?;
    let (passed, report, stderr) = check(&project)?;
    assert!(!passed, "{report:#}");
    assert_eq!(
        report["metric_limits"]["blocking"][0]["class"],
        "inline_tests"
    );
    assert!(
        !stderr.contains("softened"),
        "stricter is not softer: {stderr}"
    );

    // Looser than the class's standard and the previous commit warns.
    project.config("[limits.inline_tests]\nmax_function_cognitive_complexity = 20\n")?;
    measure(&project)?;
    let (passed, _, stderr) = check(&project)?;
    assert!(passed);
    let line = "limits: max_function_cognitive_complexity (inline tests) softened to 20, looser than the standard 16 and 11 at HEAD";
    assert!(stderr.contains(line), "{stderr}");
    Ok(())
}

/// A library whose `util` has 17 users and no dependencies of its own: its
/// locality is 96.25 (0.75 per user beyond 12) and project code's mean over
/// 19 modules 99.8.
fn shared_util(config: &str) -> Result<Project> {
    let users = (0..17).map(|index| format!("pub mod m{index};\n"));
    let project = Project::library("shared-fixture", &users.collect::<String>())?;
    project
        .append("src/lib.rs", "pub mod util;\n")?
        .write("src/util.rs", "pub fn one() -> u8 {\n    1\n}\n")?;
    for index in 0..17 {
        let body = format!("pub fn f() -> u8 {{\n    crate::util::one() + {index}\n}}\n");
        project.write(&format!("src/m{index}.rs"), &body)?;
    }
    project.config(config)?;
    Ok(project)
}

const UTIL: &str = "shared-fixture::shared_fixture::util";

fn sharing(module: &str) -> String {
    format!(
        "[limits]\nmin_mean_module_locality_score = 99.9\n[[limits.shared_modules]]\nmodule = '{module}'\nreason = 'The one helper every module calls.'\n"
    )
}

/// The limits that fail the gate. (Without identity resolution, locality
/// evidence is partial, which fails `check --fail-on limits` on its own.)
fn blocking(report: &Value) -> Vec<&str> {
    let rows = report["metric_limits"]["blocking"].as_array().into_iter();
    rows.flatten()
        .filter_map(|row| row["limit"].as_str())
        .collect()
}

#[test]
fn a_named_shared_module_counts_as_100_in_the_mean_and_warns() -> Result<()> {
    let project = shared_util("[limits]\nmin_mean_module_locality_score = 99.9\n")?;
    measure(&project)?;
    let (_, report, stderr) = check(&project)?;
    assert_eq!(blocking(&report), ["min_mean_module_locality_score"]);
    let mean = evaluation(&report, "min_mean_module_locality_score");
    assert_eq!(mean["observed"], 99.8);
    assert!(mean.get("relief").is_none(), "{mean:#}");
    assert!(
        stderr.contains("limits: soft_min_module_locality_score (project code, soft, at least 97): modules beyond it: 1; worst src/util.rs at 96.25"),
        "{stderr}"
    );

    // Named as shared, `util` counts as 100: the mean passes, and both
    // means and the acceptance are reported instead of the module's warning.
    project.config(&sharing(UTIL))?;
    measure(&project)?;
    let (_, report, stderr) = check(&project)?;
    assert!(blocking(&report).is_empty(), "{report:#}");
    let mean = evaluation(&report, "min_mean_module_locality_score");
    assert_eq!(mean["observed"], 100.0);
    assert_eq!(
        mean["relief"],
        serde_json::json!({"measured": 99.8, "judged": 100.0, "accepted": 1, "excused": 3.75})
    );
    let entry = &report["metric_limits"]["shared_modules"][0];
    assert_eq!(
        (entry["state"].as_str(), entry["users"].as_u64()),
        (Some("applied"), Some(17))
    );
    for line in [
        "limits: min_mean_module_locality_score (project code) judged at 100 with 1 shared module accepted, 3.75 points excused; measured 99.8",
        "limits: locality accepts shared-fixture::shared_fixture::util as a shared module (17 users, 3.75 points excused): The one helper every module calls.",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in {stderr}");
    }
    assert!(
        !stderr.contains("soft_min_module_locality_score"),
        "{stderr}"
    );
    Ok(())
}

/// The measured score is unchanged; a name no module has excuses nothing
/// and says so; and the previous commit is compared whether it or the
/// current config names shared modules.
#[test]
fn a_shared_module_changes_no_measurement_and_a_wrong_name_excuses_nothing() -> Result<()> {
    let project = shared_util(&sharing(UTIL))?;
    project.commit_all("shared")?;
    measure(&project)?;
    let util = project.row("SELECT locality_score FROM locality WHERE path LIKE '%src/util.rs'")?;
    assert_eq!(util["locality_score"], 96.25);

    project.config(&sharing("shared-fixture::shared_fixture::utils"))?;
    measure(&project)?;
    let (_, report, stderr) = check(&project)?;
    assert_eq!(blocking(&report), ["min_mean_module_locality_score"]);
    assert!(
        stderr.contains("limits: locality cannot accept shared-fixture::shared_fixture::utils as a shared module: it names no measured module (renamed, removed or a typo)"),
        "{stderr}"
    );
    let previous = &report["metric_limits"]["previous_commit"];
    assert_eq!(previous["revision"], "HEAD");
    assert!(previous.get("reason").is_none(), "{previous:#}");
    assert!(!stderr.contains("softened"), "{stderr}");
    Ok(())
}
