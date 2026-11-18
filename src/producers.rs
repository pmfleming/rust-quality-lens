use anyhow::Result;
use serde_json::{Value, json};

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
pub(crate) mod coverage;
mod escape_hatches;
mod function_risk;
mod hotspots;
mod map;
pub(crate) mod practices;
mod reliability;
pub(crate) mod semantic_api;
mod test_quality;
mod topology;
mod type_health;

fn produce_semantic(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
) -> Result<Value> {
    match tool {
        MeasureTool::SemanticApi => semantic_api::produce(config),
        MeasureTool::SourceExpansion => crate::semantic::expansion::produce(config, context),
        _ => unreachable!("non-semantic tool routed to semantic backend"),
    }
}

fn with_fact_identity(fact: &crate::facts::FileFacts, mut record: Value) -> Value {
    if let Some(object) = record.as_object_mut() {
        object.insert("module_id".to_string(), json!(fact.module_id));
        object.insert("package_name".to_string(), json!(fact.package_name));
        object.insert("target_name".to_string(), json!(fact.target_name));
        object.insert("identity_backend".to_string(), json!(fact.identity_backend));
    }
    record
}

/// Runs one producer. `evidence` sees rows already written in this run, so
/// dependent producers read the current run rather than older evidence.
pub(crate) fn produce_measurement(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    evidence: &Transaction<'_>,
) -> Result<Produced> {
    Ok(match tool {
        MeasureTool::Hotspots => hotspots::produce(context),
        MeasureTool::Reliability => reliability::produce(config, context),
        MeasureTool::Clones => clones::produce(config, context)?,
        MeasureTool::EscapeHatches => escape_hatches::produce(context),
        MeasureTool::TypeHealth => type_health::produce(config, context),
        MeasureTool::Coverage => coverage::produce(config, context)?,
        MeasureTool::FunctionRisk => function_risk::produce(config, context, evidence),
        MeasureTool::BalanceRisk => document(crate::balance_risk::produce(config, context))?,
        MeasureTool::ArchitectureRules => architecture_rules::produce(config, context)?,
        MeasureTool::TestQuality => document(test_quality::produce(config, context, evidence))?,
        MeasureTool::ApiHealth => document(api_health::produce(config, context))?,
        MeasureTool::SemanticApi | MeasureTool::SourceExpansion => {
            document(produce_semantic(tool, config, context))?
        }
        MeasureTool::Correctness | MeasureTool::CorrectnessRun => correctness::produce(
            config,
            context,
            evidence,
            matches!(tool, MeasureTool::CorrectnessRun),
        )?,
        MeasureTool::Locality => topology::locality(context),
        MeasureTool::Leverage => topology::leverage(context),
        MeasureTool::ModuleCohesion => cohesion::produce(config, context)?,
        MeasureTool::Map => map::produce(config, context, evidence)?,
        MeasureTool::Practices => document(practices::produce(config, context))?,
        MeasureTool::SlowPractices => document(practices::produce_slow(config, context))?,
        MeasureTool::All => unreachable!("measure all expands to individual tools"),
    })
}

fn document(value: Result<Value>) -> Result<Produced> {
    value.map(Produced::Document)
}
