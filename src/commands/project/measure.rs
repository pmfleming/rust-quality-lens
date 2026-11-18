use anyhow::Result;
use serde_json::Value;

use crate::config::LensConfig;
use crate::contracts::{artifact_document, tool_confidence};
use crate::facts::RunContext;
use crate::measurement::{Produced, Publication, publish_in};
use crate::producers;
use crate::store::{Store, Transaction};
use crate::tool::MeasureTool;

pub(super) fn run(tool: MeasureTool, config: LensConfig) -> Result<()> {
    let tools = if matches!(tool, MeasureTool::All) {
        MeasureTool::all_tools()
    } else {
        vec![tool]
    };
    let context = RunContext::new(&config, &tools)?;
    let store = Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        measure_into(transaction, &config, &context, &tools)?;
        context.snapshot.ensure_unchanged(&config)
    })?;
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

/// Produces and publishes each tool in order inside `transaction`, so later
/// tools read the rows earlier tools wrote in the same run. Returns each
/// tool's JSON view for in-process consumers.
pub(crate) fn measure_into(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tools: &[MeasureTool],
) -> Result<Vec<(MeasureTool, Value)>> {
    let mut views = Vec::new();
    for tool in tools {
        let produced = producers::produce_measurement(tool, config, context, transaction)?;
        let view = produced.json();
        for publication in publications(tool, config, context, produced)? {
            publish_in(transaction, config, &context.snapshot, &publication)?;
        }
        views.push((tool.clone(), view));
    }
    Ok(views)
}

fn publications(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    produced: Produced,
) -> Result<Vec<Publication>> {
    match produced {
        Produced::Document(payload) => {
            let mut publications = Vec::new();
            if matches!(tool, MeasureTool::Correctness | MeasureTool::CorrectnessRun) {
                publications.push(Publication::new(
                    "test-catalog".into(),
                    "test_catalog.json",
                    payload["tests"].clone(),
                ));
            }
            let document = artifact_document(tool, config, context, payload)?;
            publications.push(Publication::new(tool.name(), tool.output_file(), document));
            Ok(publications)
        }
        Produced::Rows(output) => {
            let confidence = tool_confidence(tool, context, output.confidence)?;
            Ok(vec![Publication::rows(
                tool.name(),
                serde_json::to_value(confidence)?,
                output.rows,
            )])
        }
    }
}
