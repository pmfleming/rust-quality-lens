use anyhow::{Result, bail};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::Produced;
use crate::store::Transaction;
use crate::tool::MeasureTool;

pub(crate) mod api_health;
mod architecture_rules;
mod clones;
mod cohesion;
mod correctness;
mod coverage;
mod escape_hatches;
mod function_risk;
mod hotspots;
mod map;
mod practices;
mod reliability;
pub(crate) mod semantic_api;
mod test_quality;
mod topology;
mod type_health;

/// Runs one producer. `evidence` sees rows already written in this run, so
/// dependent producers read the current run rather than older evidence.
pub(crate) fn produce_measurement(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    evidence: &Transaction<'_>,
) -> Result<Produced> {
    if let Some(document) = produce_document(tool, config, context, evidence) {
        return document.map(Produced::Document);
    }
    match tool {
        MeasureTool::Hotspots => Ok(hotspots::produce(context)),
        MeasureTool::Reliability => Ok(reliability::produce(&config.project_root, context)),
        MeasureTool::Clones => clones::produce(config, context),
        MeasureTool::EscapeHatches => Ok(escape_hatches::produce(context)),
        MeasureTool::TypeHealth => Ok(type_health::produce(config, context)),
        MeasureTool::Coverage => coverage::produce(config, context),
        MeasureTool::FunctionRisk => {
            function_risk::produce(&config.project_root, context, evidence)
        }
        MeasureTool::ArchitectureRules => {
            architecture_rules::produce(&config.architecture, &config.project_root, context)
        }
        MeasureTool::Correctness | MeasureTool::CorrectnessRun => correctness::produce(
            config,
            context,
            evidence,
            matches!(tool, MeasureTool::CorrectnessRun),
        ),
        MeasureTool::Locality => Ok(topology::locality(context)),
        MeasureTool::Leverage => Ok(topology::leverage(context)),
        MeasureTool::ModuleCohesion => cohesion::produce(config, context),
        MeasureTool::Map => map::produce(config, context, evidence),
        _ => bail!("{} is not a single measurement", tool.name()),
    }
}

/// The output of a producer that still builds a JSON document, if `tool`'s does.
fn produce_document(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    evidence: &Transaction<'_>,
) -> Option<Result<serde_json::Value>> {
    Some(match tool {
        MeasureTool::BalanceRisk => {
            crate::balance_risk::produce(&config.balance_risk, &config.project_root, context)
        }
        MeasureTool::TestQuality => test_quality::produce(config, context, evidence),
        MeasureTool::ApiHealth => api_health::produce(&config.project_root, context),
        MeasureTool::SemanticApi => semantic_api::produce(config),
        MeasureTool::SourceExpansion => crate::semantic::expansion::produce(config, context),
        MeasureTool::Practices => practices::produce(config, context, |checkpoints| {
            let observed =
                context.observe_tests(config, evidence, "practices", checkpoints, false)?;
            Ok((observed.outcome.clone(), observed.json()))
        }),
        MeasureTool::SlowPractices => practices::produce_slow(config, context),
        _ => return None,
    })
}
