use anyhow::Result;
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::facts::RunContext;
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
mod semantic_api;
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
        MeasureTool::CompilerInventory => context
            .compiler_inventory
            .as_ref()
            .map(|inventory| inventory.report(context.snapshot.fingerprint["complete"] == true))
            .ok_or_else(|| anyhow::anyhow!("compiler inventory was not requested")),
        _ => unreachable!("non-semantic tool routed to semantic backend"),
    }
}

fn json_f64(row: &Value, key: &str) -> f64 {
    row[key].as_f64().unwrap_or(f64::NEG_INFINITY)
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

pub(crate) fn produce_measurement(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
) -> Result<Value> {
    match tool {
        MeasureTool::Hotspots => hotspots::produce(config, context),
        MeasureTool::Clones => clones::produce(config, context),
        MeasureTool::EscapeHatches => escape_hatches::produce(config, context),
        MeasureTool::TypeHealth => type_health::produce(config, context),
        MeasureTool::Reliability => reliability::produce(config, context),
        MeasureTool::BalanceRisk => crate::balance_risk::produce(config, context),
        MeasureTool::ArchitectureRules => architecture_rules::produce(config, context),
        MeasureTool::TestQuality => test_quality::produce(config, context),
        MeasureTool::ApiHealth => api_health::produce(config, context),
        MeasureTool::SemanticApi
        | MeasureTool::SourceExpansion
        | MeasureTool::CompilerInventory => produce_semantic(tool, config, context),
        MeasureTool::Correctness | MeasureTool::CorrectnessRun => {
            correctness::produce(config, context, matches!(tool, MeasureTool::CorrectnessRun))
        }
        MeasureTool::Locality => topology::locality(context),
        MeasureTool::Leverage => topology::leverage(context),
        MeasureTool::ModuleCohesion => cohesion::produce(config, context),
        MeasureTool::Map => map::produce(config, context),
        MeasureTool::Coverage => coverage::produce(config, context),
        MeasureTool::FunctionRisk => function_risk::produce(config, context),
        MeasureTool::Practices => practices::produce(config, context),
        MeasureTool::All => unreachable!(),
    }
}
