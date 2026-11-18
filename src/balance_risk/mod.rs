//! Advisory, explicitly selected manual protocol analysis; not type or lifetime proof.
mod flow;
mod inventory;
pub(crate) mod rows;
#[cfg(test)]
mod tests;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Component, Path},
};

use crate::{config::LensConfig, facts::RunContext};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) pairs: Vec<Pair>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pair {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) receiver: String,
    pub(crate) enter: String,
    pub(crate) leave: String,
    /// Explicit reviewed baseline, not an automatically moving threshold.
    pub(crate) baseline_manual_sites: Option<usize>,
}

impl Config {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.pairs.len() <= 64,
            "balance_risk supports at most 64 pairs"
        );
        let mut ids = BTreeSet::new();
        let mut selections = BTreeSet::new();
        for pair in &self.pairs {
            ensure!(
                !pair.id.trim().is_empty() && ids.insert(&pair.id),
                "duplicate or empty balance_risk pair id"
            );
            ensure!(
                selections.insert((&pair.path, &pair.receiver)),
                "duplicate balance_risk receiver selection"
            );
            let path = Path::new(&pair.path);
            ensure!(
                !path.is_absolute()
                    && path.extension().is_some_and(|ext| ext == "rs")
                    && path
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                    && !pair.path.contains('\\')
                    && pair
                        .path
                        .split('/')
                        .all(|part| !matches!(part, "" | "." | "..")),
                "balance_risk path must be a project-relative .rs file without dot/parent components"
            );
            let receiver: syn::Expr = syn::parse_str(&pair.receiver)?;
            ensure!(
                inventory::receiver_name(&receiver).as_deref() == Some(&pair.receiver),
                "balance_risk receiver must be a simple path or named-field chain, e.g. self.lexical"
            );
            let _: syn::Ident = syn::parse_str(&pair.enter)?;
            let _: syn::Ident = syn::parse_str(&pair.leave)?;
            ensure!(
                pair.enter != pair.leave,
                "balance_risk enter and leave must differ"
            );
        }
        Ok(())
    }
}

pub(crate) fn config_schema() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{"pairs":{"type":"array","maxItems":64,"items":{
        "type":"object","additionalProperties":false,"required":["id","path","receiver","enter","leave"],"properties":{
            "id":{"type":"string","minLength":1},"path":{"type":"string"},"receiver":{"type":"string"},
            "enter":{"type":"string"},"leave":{"type":"string"},"baseline_manual_sites":{"type":"integer","minimum":0}
        }
    }}}})
}

pub(crate) fn validate_report(payload: &Value) -> Result<()> {
    ensure!(
        payload["model_version"] == 1,
        "unsupported balance risk model"
    );
    ensure!(
        matches!(
            payload["status"].as_str(),
            Some("disabled" | "evaluated" | "partial")
        ),
        "invalid balance risk status"
    );
    ensure!(
        payload["pairs"].is_array()
            && payload["findings"].is_array()
            && payload["limitations"].is_array()
            && payload["summary"].is_object(),
        "invalid balance risk payload"
    );
    for finding in payload["findings"].as_array().into_iter().flatten() {
        ensure!(
            matches!(
                finding["rule_id"].as_str(),
                Some(
                    "rust.balance.potential-imbalance"
                        | "rust.balance.manual-sites-increase"
                        | "rust.balance.unknown"
                )
            ),
            "unknown balance signal"
        );
        ensure!(
            finding["pair_id"].is_string()
                && finding["path"].is_string()
                && finding["line"].as_u64().is_some_and(|line| line > 0),
            "balance signal lacks location/selection"
        );
    }
    Ok(())
}

pub(crate) fn produce(config: &LensConfig, context: &RunContext) -> Result<Value> {
    let mut pairs = Vec::new();
    let mut findings = Vec::new();
    let mut unknown = Vec::new();
    for pair in &config.balance_risk.pairs {
        let result = read_source(config, context, pair).and_then(|source| analyze(pair, &source));
        let row = match result {
            Ok(row) => row,
            Err(error) => json!({"id":pair.id,"path":pair.path,"receiver":pair.receiver,
                "status":"unknown","manual_sites":null,"observed_manual_sites":0,
                "baseline_manual_sites":pair.baseline_manual_sites,"manual_sites_increase":null,
                "functions":[],"findings":[],"unknown_reasons":[format!("{error:#}")]}),
        };
        if row["status"] == "unknown" {
            unknown.push(format!(
                "{}: balance analysis has unknown scope or paths",
                pair.id
            ));
            findings.push(json!({"rule_id":"rust.balance.unknown","severity":"advisory","status":"incomplete",
                "path":pair.path,"line":1,"pair_id":pair.id,
                "message":format!("{}: balance coverage is unknown; inspect pair/function reasons", pair.id)}));
        }
        findings.extend(row["findings"].as_array().into_iter().flatten().cloned());
        pairs.push(row);
    }
    let enabled = !pairs.is_empty();
    let observed = pairs
        .iter()
        .filter_map(|row| row["observed_manual_sites"].as_u64())
        .sum::<u64>();
    let known_sites = pairs.iter().all(|row| row["manual_sites"].is_number());
    let potential = findings
        .iter()
        .filter(|row| row["rule_id"] == "rust.balance.potential-imbalance")
        .count();
    Ok(
        json!({"model_version":1,"status":if !enabled {"disabled"} else if unknown.is_empty() {"evaluated"} else {"partial"},
            "scope":"configured receiver spellings in authored function bodies; no type resolution, macro expansion or cfg selection",
            "summary":{"pair_count":pairs.len(),"manual_sites":(enabled && known_sites).then_some(observed),
                "observed_manual_sites":observed,"potential_imbalance_locations":potential,"unknown_pairs":unknown.len()},
            "pairs":pairs,"findings":findings,
            "limitations":["Advisory intraprocedural normal/error-return paths only; no unwind, cancellation, concurrency or interprocedural proof",
                "Configured receiver spelling identifies a protocol by declaration, not compiler-resolved type or alias identity",
                "Balanced supported paths assume other calls return normally and cannot mutate the selected receiver through hidden aliases or global state",
                "Branch conditions are not solved: reported paths are potential, not proven feasible executions",
                "Manual sites count authored enter calls, not executions, defects or macro-generated calls; each file/receiver has one configured protocol"],
            "measurement_confidence":crate::measurement::evidence_confidence("configured_manual_balance_paths", &["configured_source_files"], &[], &unknown)
        }),
    )
}

fn read_source(config: &LensConfig, context: &RunContext, pair: &Pair) -> Result<String> {
    let path = config.project_root.join(&pair.path);
    ensure!(
        context.source_files.contains(&path),
        "selected file is outside measured source_roots or missing"
    );
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "selected source must be a regular non-symlink file"
    );
    ensure!(
        path.canonicalize()?
            .starts_with(config.project_root.canonicalize()?),
        "selected source escapes project root"
    );
    const LIMIT: u64 = 2 * 1024 * 1024;
    ensure!(
        metadata.len() <= LIMIT,
        "balance source exceeds 2 MiB limit"
    );
    let mut text = String::new();
    fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= LIMIT,
        "balance source exceeds 2 MiB limit"
    );
    Ok(text)
}

fn analyze(pair: &Pair, source: &str) -> Result<Value> {
    let file = syn::parse_file(source)?;
    let (functions, scope_unknown) = inventory::functions(pair, &file);
    let observed = functions
        .iter()
        .map(|row| row["enter_sites"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let leave_sites = functions
        .iter()
        .map(|row| row["leave_sites"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let matched = observed + leave_sites > 0;
    let mut unknown_reasons = scope_unknown;
    if !matched {
        unknown_reasons.push("no configured enter/leave sites found; check selection (absence is not a balanced protocol)".into());
    }
    let mut findings = functions
        .iter()
        .flat_map(|row| row["findings"].as_array().into_iter().flatten().cloned())
        .collect::<Vec<_>>();
    let increase = pair
        .baseline_manual_sites
        .map(|baseline| observed.saturating_sub(baseline));
    if increase.is_some_and(|count| count > 0) {
        findings.push(json!({"rule_id":"rust.balance.manual-sites-increase","severity":"warning","status":"observed",
            "pair_id":pair.id,"path":pair.path,"line":1,"baseline":pair.baseline_manual_sites,"observed":observed,
            "message":format!("{}: manual entry sites increased to {observed} from baseline {}; maintenance exposure, not a defect count", pair.id, pair.baseline_manual_sites.unwrap_or(0))}));
    }
    let complete =
        unknown_reasons.is_empty() && functions.iter().all(|row| row["status"] != "unknown");
    Ok(
        json!({"id":pair.id,"path":pair.path,"receiver":pair.receiver,"enter":pair.enter,"leave":pair.leave,
        "status":if complete {"evaluated"} else {"unknown"},
        "manual_sites":matched.then_some(observed),"observed_manual_sites":observed,
        "baseline_manual_sites":pair.baseline_manual_sites,"manual_sites_increase":matched.then_some(increase).flatten(),
        "functions":functions,"findings":findings,"unknown_reasons":unknown_reasons}),
    )
}
