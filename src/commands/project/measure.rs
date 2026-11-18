use anyhow::Result;

use crate::config::LensConfig;
use crate::contracts::artifact_document;
use crate::facts::RunContext;
use crate::measurement::{Publication, publish};
use crate::producers;
use crate::tool::MeasureTool;

pub(super) fn run(tool: MeasureTool, config: LensConfig) -> Result<()> {
    let tools = if matches!(tool, MeasureTool::All) {
        MeasureTool::all_tools()
    } else {
        vec![tool]
    };
    let context = RunContext::new(&config, &tools)?;
    let mut publications = Vec::new();
    for tool in &tools {
        let payload = producers::produce_measurement(tool, &config, &context)?;
        if matches!(tool, MeasureTool::Correctness | MeasureTool::CorrectnessRun) {
            publications.push(Publication::new(
                "test-catalog".into(),
                "test_catalog.json",
                payload["tests"].clone(),
            ));
        }
        let document = artifact_document(tool, &config, &context, payload)?;
        publications.push(Publication::new(tool.name(), tool.output_file(), document));
    }
    publish(&config, &context.snapshot, &publications)?;
    let store = crate::store::Store::open(&config.output_dir)?;
    for tool in tools {
        let gaps = store
            .rows::<crate::schema::ArtifactGap>(&tool.name())?
            .into_iter()
            .filter(|gap| gap.kind != "required")
            .count();
        let complete = store
            .rows::<crate::schema::Artifact>(&tool.name())?
            .first()
            .is_some_and(|artifact| artifact.complete);
        println!(
            "{}: {}",
            tool.name(),
            if complete {
                "complete".to_string()
            } else {
                format!("partial ({gaps} gaps)")
            }
        );
    }
    println!("Evidence written to {}", store.path().display());
    Ok(())
}
