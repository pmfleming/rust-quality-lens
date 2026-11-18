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
    match tool {
        MeasureTool::Hotspots => return Ok(hotspots::produce(context)),
        MeasureTool::Reliability => return Ok(reliability::produce(config, context)),
        MeasureTool::Clones => return clones::produce(config, context),
        MeasureTool::EscapeHatches => return Ok(escape_hatches::produce(context)),
        MeasureTool::TypeHealth => return Ok(type_health::produce(config, context)),
        _ => {}
    }
    document(match tool {
        MeasureTool::Hotspots
        | MeasureTool::Reliability
        | MeasureTool::Clones
        | MeasureTool::EscapeHatches
        | MeasureTool::TypeHealth => {
            unreachable!("typed above")
        }
        MeasureTool::BalanceRisk => crate::balance_risk::produce(config, context),
        MeasureTool::ArchitectureRules => architecture_rules::produce(config, context),
        MeasureTool::TestQuality => test_quality::produce(config, context, evidence),
        MeasureTool::ApiHealth => api_health::produce(config, context),
        MeasureTool::SemanticApi | MeasureTool::SourceExpansion => {
            produce_semantic(tool, config, context)
        }
        MeasureTool::Correctness | MeasureTool::CorrectnessRun => {
            correctness::produce(config, context, matches!(tool, MeasureTool::CorrectnessRun))
        }
        MeasureTool::Locality => topology::locality(context),
        MeasureTool::Leverage => topology::leverage(context),
        MeasureTool::ModuleCohesion => cohesion::produce(config, context),
        MeasureTool::Map => map::produce(config, context, evidence),
        MeasureTool::Coverage => coverage::produce(config, context),
        MeasureTool::FunctionRisk => function_risk::produce(config, context),
        MeasureTool::Practices => practices::produce(config, context),
        MeasureTool::All => unreachable!(),
    })
}

fn document(value: Result<Value>) -> Result<Produced> {
    value.map(Produced::Document)
}
