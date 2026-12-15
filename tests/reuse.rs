//! `measure` reuses current static evidence: complete, from the same inputs,
//! rqlens build and evidence of other tools. Anything else is measured again.
#[path = "support/project.rs"]
pub mod project;
use anyhow::Result;
use project::Project;
use serde_json::Value;

/// Runs `rqlens measure <tools>`; the tools it reused.
fn reused(project: &Project, tools: &[&str]) -> Result<Vec<String>> {
    let args = std::iter::once("measure").chain(tools.iter().copied());
    let output = project.run(&args.collect::<Vec<_>>())?;
    let stdout = String::from_utf8(output.stdout)?;
    let reused = stdout
        .lines()
        .filter(|line| line.contains(", reused: measured "));
    Ok(reused
        .filter_map(|line| line.split(':').next())
        .map(str::to_string)
        .collect())
}

fn hotspots(project: &Project) -> Result<Value> {
    Ok(serde_json::json!([
        project.query("SELECT * FROM module_hotspot")?,
        project.query("SELECT * FROM artifact WHERE tool = 'hotspots'")?,
    ]))
}

#[test]
fn current_evidence_is_reused_until_a_source_or_the_configuration_changes() -> Result<()> {
    let project = Project::library("reuse-fixture", "pub fn one() -> u8 { 1 }\n")?;
    let tools = ["hotspots", "escape-hatches"];
    assert!(reused(&project, &tools)?.is_empty(), "nothing to reuse yet");
    let first = hotspots(&project)?;
    assert_eq!(reused(&project, &tools)?, tools);
    assert_eq!(
        hotspots(&project)?,
        first,
        "reused evidence keeps its rows and the time it was measured"
    );

    let edited = "pub fn one(flag: bool) -> u8 {\n    if flag { 1 } else { 2 }\n}\n";
    project.write("src/lib.rs", edited)?;
    assert!(reused(&project, &tools)?.is_empty(), "a source edit");
    assert_ne!(hotspots(&project)?, first);
    assert_eq!(reused(&project, &tools)?, tools);

    project.config("[verification]\ntimeout_seconds = 901\n")?;
    assert!(
        reused(&project, &tools)?.is_empty(),
        "a configuration change, even one hotspots does not read"
    );
    Ok(())
}

#[test]
fn partial_evidence_is_measured_again() -> Result<()> {
    let source = "macro_rules! make { () => { pub fn made() {} } }\nmake!();\n";
    let project = Project::library("partial-fixture", source)?;
    for _ in 0..2 {
        assert!(reused(&project, &["hotspots"])?.is_empty());
    }
    let artifact = project.row("SELECT complete FROM artifact WHERE tool = 'hotspots'")?;
    assert_eq!(artifact["complete"], 0, "an unexpanded item macro is a gap");
    Ok(())
}

#[test]
fn a_reader_is_measured_again_when_evidence_it_read_changed() -> Result<()> {
    let source = "pub fn one() -> u8 { 1 }\n#[test]\nfn one_is_one() { assert_eq!(one(), 1); }\n";
    let project = Project::library("reader-fixture", source)?;
    project
        .write("testing.toml", "version = 1\nbehaviors = []\n")?
        .config("[testing_policy]\nmanifest = 'testing.toml'\n")?;
    let clones = || -> Result<Value> {
        project.row("SELECT status FROM contextual_evidence WHERE artifact = 'clones'")
    };
    assert!(reused(&project, &["test-quality"])?.is_empty());
    assert_eq!(clones()?["status"], "unavailable");
    assert_eq!(reused(&project, &["test-quality"])?, ["test-quality"]);

    assert!(reused(&project, &["clones"])?.is_empty());
    assert!(
        reused(&project, &["test-quality"])?.is_empty(),
        "clones evidence it reads appeared"
    );
    assert_eq!(clones()?["status"], "current");

    let measured_at = "SELECT measured_at FROM artifact WHERE tool = 'clones'";
    let before = project.row(measured_at)?;
    assert!(reused(&project, &["clones", "--no-reuse"])?.is_empty());
    assert_ne!(project.row(measured_at)?, before, "measured again");
    assert_eq!(
        reused(&project, &["test-quality"])?,
        ["test-quality"],
        "clones measured again with the same rows"
    );

    // correctness-run executes the tests in every run and is never reused;
    // its rows record the run's duration and output, so its reader in the
    // same run is measured again each time.
    let run_and_read = ["correctness-run", "test-quality"];
    for _ in 0..2 {
        assert!(reused(&project, &run_and_read)?.is_empty());
    }
    assert_eq!(reused(&project, &["test-quality"])?, ["test-quality"]);
    Ok(())
}
