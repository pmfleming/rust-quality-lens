use anyhow::Result;

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{Publication, publish_in};
use crate::producers;
use crate::store::{Store, Transaction};
use crate::tool::MeasureTool;

/// Measures the tools `requested` selects ([`MeasureTool::selection`]) from
/// one input snapshot and publishes them in one transaction. Returns the run's
/// context, whose snapshot the check before publishing found current.
pub(super) fn run(requested: &[MeasureTool], config: LensConfig) -> Result<RunContext> {
    let tools = MeasureTool::selection(requested);
    let context = RunContext::new(&config, &tools)?;
    let store = Store::open(&config.output_dir)?;
    store.transaction(|transaction| {
        measure_into(transaction, &config, &context, &tools)?;
        context
            .snapshot
            .ensure_unchanged(&config, "before publishing")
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
    Ok(context)
}

/// Produces and publishes each tool in order inside `transaction`, so later
/// tools read the rows earlier tools wrote in the same run.
pub(crate) fn measure_into(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tools: &[MeasureTool],
) -> Result<()> {
    for tool in tools {
        let started = std::time::Instant::now();
        crate::runs::tool_started(&tool.name());
        let produced = producers::produce_measurement(tool, config, context, transaction)?;
        let publication = Publication::from_produced(tool, config, context, produced)?;
        publish_in(transaction, config, &context.snapshot, &publication)?;
        crate::runs::tool_timed(&publication.tool, started.elapsed());
    }
    Ok(())
}
