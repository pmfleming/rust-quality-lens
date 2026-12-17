use anyhow::Result;

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{InputSnapshot, Publication, Reuse, is_static, publish_in, status};
use crate::producers;
use crate::store::{Store, Transaction};
use crate::tool::MeasureTool;

/// What a `measure` may use instead of producing or executing again.
#[derive(Clone, Copy)]
pub(super) struct Options {
    /// Current static evidence and stored passed test runs (`--no-reuse`).
    pub(super) reuse: bool,
    /// The coverage run's tests for correctness-run (`--no-coverage-tests`).
    pub(super) coverage_tests: bool,
}

/// Measures the tools `requested` selects ([`MeasureTool::selection`]) from
/// one input snapshot, publishing them group by group as each passes its
/// check and reusing what `options` allows ([`measure`]). Returns the input
/// snapshot the last check found current.
pub(super) fn run(
    requested: &[MeasureTool],
    config: LensConfig,
    options: Options,
) -> Result<InputSnapshot> {
    let tools = MeasureTool::selection(requested);
    let store = Store::open(&config.output_dir)?;
    let snapshot = InputSnapshot::capture(&config);
    let context = measure(&store, &config, snapshot, &tools, options)?;
    println!("Evidence written to {}", store.path().display());
    Ok(context.snapshot)
}

/// Measures `tools` on the inputs of `snapshot` into `store`, one
/// transaction per publication group ([`groups`]): a group is published
/// once its tools have been produced and the inputs still match the
/// snapshot, so a change found later discards only the group in progress.
/// With `reuse`, a tool whose evidence is current is left as it is
/// ([`Reuse`]), and only what the other tools read is prepared. A tool's
/// line is printed once its group has been published.
fn measure(
    store: &Store,
    config: &LensConfig,
    snapshot: InputSnapshot,
    tools: &[MeasureTool],
    options: Options,
) -> Result<RunContext> {
    let reuse = Reuse::new(config, &snapshot, options.reuse);
    let needed = store.transaction(|transaction| reuse.needed(transaction, tools))?;
    let mut context = RunContext::prepare(config, snapshot, &needed)?;
    // When practices runs the plain tests later in this run, correctness-run
    // runs them first and practices shares that observation.
    let plain_follows = tools.contains(&MeasureTool::Practices);
    context.allow_test_sources(options.reuse, options.coverage_tests && !plain_follows);
    let mut checked = false;
    for group in groups(config, tools) {
        let reused = store.transaction(|transaction| {
            publish_group(transaction, config, &context, group, &reuse)
        })?;
        for (tool, reused) in group.iter().zip(&reused) {
            let note = context.test_note(&tool.name());
            report(store, tool, reused.as_deref(), note)?;
        }
        checked = reused.iter().any(Option::is_none);
    }
    // Callers judge evidence against this snapshot: prove it current even
    // when the last group published nothing.
    if !checked {
        context
            .snapshot
            .ensure_unchanged(config, "before publishing")?;
    }
    Ok(context)
}

/// Produces the tools of `group` inside `transaction` and, when any was
/// produced rather than reused, checks the inputs before the group is
/// committed. Returns when each reused tool's evidence was measured.
fn publish_group(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    group: &[MeasureTool],
    reuse: &Reuse<'_>,
) -> Result<Vec<Option<String>>> {
    let reused = group
        .iter()
        .map(|tool| measure_tool(transaction, config, context, tool, reuse))
        .collect::<Result<Vec<_>>>()?;
    if reused.iter().any(Option::is_none) {
        let names = group.iter().map(MeasureTool::name).collect::<Vec<_>>();
        let checkpoint = format!("before publishing {}", names.join(", "));
        context.snapshot.ensure_unchanged(config, &checkpoint)?;
    }
    Ok(reused)
}

/// The run's publication groups, in order: each tool that executes the
/// project or reads files outside the fingerprint on its own, and each run
/// of consecutive static tools together. A late change thus never discards
/// a published coverage or test run, while static tools, which take
/// seconds, share one check of the inputs.
fn groups<'a>(
    config: &LensConfig,
    tools: &'a [MeasureTool],
) -> impl Iterator<Item = &'a [MeasureTool]> {
    tools.chunk_by(|first, second| is_static(config, first) && is_static(config, second))
}

/// Prints how `tool`'s evidence stands, when it was measured if it was
/// `reused`, and how it observed the tests (`note`).
fn report(
    store: &Store,
    tool: &MeasureTool,
    reused: Option<&str>,
    note: Option<String>,
) -> Result<()> {
    let name = tool.name();
    let status = status(store, &name)?;
    match (reused, note) {
        (Some(at), _) => println!("{name}: {status}, reused: measured {at} from the same inputs"),
        (None, Some(note)) => println!("{name}: {status}; {note}"),
        (None, None) => println!("{name}: {status}"),
    }
    Ok(())
}

/// Produces and publishes every tool of `tools` in order inside one
/// `transaction`, reusing none and without checking the inputs, for callers
/// that prepared `context` for all of them and check before committing.
pub(crate) fn produce_into(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tools: &[MeasureTool],
) -> Result<()> {
    let reuse = Reuse::new(config, &context.snapshot, false);
    for tool in tools {
        measure_tool(transaction, config, context, tool, &reuse)?;
    }
    Ok(())
}

/// Produces `tool` and publishes it inside `transaction`, where later tools
/// read it, unless `reuse` finds its evidence current: then it is left as
/// it is and the time it was measured is returned.
fn measure_tool(
    transaction: &Transaction<'_>,
    config: &LensConfig,
    context: &RunContext,
    tool: &MeasureTool,
    reuse: &Reuse<'_>,
) -> Result<Option<String>> {
    let started = std::time::Instant::now();
    let name = tool.name();
    crate::runs::tool_started(&name);
    if let Some(measured_at) = reuse.current(transaction, tool)? {
        crate::runs::phase("evidence-reused").detail(format!("measured {measured_at}"));
        crate::runs::tool_timed(&name, started.elapsed());
        return Ok(Some(measured_at));
    }
    // A tool found current when the run started is produced only if
    // another process replaced what it reads in the meantime.
    anyhow::ensure!(
        context.prepared_for(tool),
        "{name} must be measured, but its inputs were not prepared: evidence it reads changed \
         after this run started; measure again"
    );
    transaction.take_reads();
    let produced = producers::produce_measurement(tool, config, context, transaction)?;
    let reads = transaction.take_reads();
    let publication = Publication::from_produced(tool, &config.project_root, context, produced)?;
    publish_in(transaction, config, &context.snapshot, &publication)?;
    reuse.record(transaction, tool, reads)?;
    crate::runs::tool_timed(&publication.tool, started.elapsed());
    Ok(None)
}
