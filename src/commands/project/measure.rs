use anyhow::Result;

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{InputSnapshot, Publication, Reuse, publish_in, status};
use crate::producers;
use crate::store::{Store, Transaction};
use crate::tool::MeasureTool;

/// A tool `measure` left as it was, and when its evidence was measured.
pub(crate) struct Reused {
    pub(crate) tool: String,
    pub(crate) measured_at: String,
}

/// Measures the tools `requested` selects ([`MeasureTool::selection`]) from
/// one input snapshot and publishes them in one transaction, reusing current
/// evidence with `reuse` ([`measure`]). Returns the run's context, whose
/// snapshot the check before publishing found current.
pub(super) fn run(
    requested: &[MeasureTool],
    config: LensConfig,
    reuse: bool,
) -> Result<RunContext> {
    let tools = MeasureTool::selection(requested);
    let store = Store::open(&config.output_dir)?;
    let snapshot = InputSnapshot::capture(&config);
    let (context, reused) = measure(&store, &config, snapshot, &tools, reuse)?;
    for tool in tools {
        let name = tool.name();
        let status = status(&store, &name)?;
        match reused.iter().find(|reused| reused.tool == name) {
            Some(reused) => println!(
                "{name}: {status}, reused: measured {} from the same inputs",
                reused.measured_at
            ),
            None => println!("{name}: {status}"),
        }
    }
    println!("Evidence written to {}", store.path().display());
    Ok(context)
}

/// Measures `tools` on the inputs of `snapshot` into `store` in one
/// transaction. With `reuse`, a tool whose evidence is current is left as it
/// is ([`Reuse`]) and returned, and only what the other tools read is
/// prepared.
fn measure(
    store: &Store,
    config: &LensConfig,
    snapshot: InputSnapshot,
    tools: &[MeasureTool],
    reuse: bool,
) -> Result<(RunContext, Vec<Reused>)> {
    store.transaction(|transaction| {
        let reuse = Reuse::new(config, &snapshot, reuse);
        let needed = reuse.needed(transaction, tools)?;
        let context = RunContext::prepare(config, snapshot, &needed)?;
        let reused = measure_into(transaction, config, &context, tools, &reuse)?;
        context
            .snapshot
            .ensure_unchanged(config, "before publishing")?;
        Ok((context, reused))
    })
}

/// Produces and publishes every tool of `tools` in order inside
/// `transaction`, reusing none, for callers that prepared `context` for all
/// of them.
pub(crate) fn produce_into(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tools: &[MeasureTool],
) -> Result<()> {
    let reuse = Reuse::new(config, &context.snapshot, false);
    measure_into(transaction, config, context, tools, &reuse).map(drop)
}

/// Produces and publishes each tool in order inside `transaction`, so later
/// tools read the rows earlier tools wrote in the same run, except the tools
/// whose evidence `reuse` finds current, which are returned.
fn measure_into(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tools: &[MeasureTool],
    reuse: &Reuse<'_>,
) -> Result<Vec<Reused>> {
    let mut reused = Vec::new();
    for tool in tools {
        let started = std::time::Instant::now();
        let name = tool.name();
        crate::runs::tool_started(&name);
        if let Some(measured_at) = reuse.current(transaction, tool)? {
            crate::runs::phase("evidence-reused").detail(format!("measured {measured_at}"));
            crate::runs::tool_timed(&name, started.elapsed());
            reused.push(Reused {
                tool: name,
                measured_at,
            });
            continue;
        }
        anyhow::ensure!(
            context.prepared_for(tool),
            "{name} must be measured, but its inputs were not prepared"
        );
        transaction.take_reads();
        let produced = producers::produce_measurement(tool, config, context, transaction)?;
        let reads = transaction.take_reads();
        let publication = Publication::from_produced(tool, config, context, produced)?;
        publish_in(transaction, config, &context.snapshot, &publication)?;
        reuse.record(transaction, tool, reads)?;
        crate::runs::tool_timed(&publication.tool, started.elapsed());
    }
    Ok(reused)
}
