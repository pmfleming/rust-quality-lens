#![allow(dead_code, reason = "shared by test crates that each use a subset")]
//! A tool's evidence read back from lens.db through `rqlens query`:
//! completeness, gap reasons and rows, shaped like the former artifacts.
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

pub fn query(config: &Path, sql: &str) -> Result<Vec<Value>> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .args(["query", "--config"])
        .arg(config)
        .arg(sql)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// `{measurement_confidence: {complete, partial, <gap kind>: [...]}, records: [...]}`
/// for `tool`, with records taken from `table`.
pub fn document(config: &Path, tool: &str, table: &str) -> Result<Value> {
    let artifact = query(
        config,
        &format!("SELECT complete, input_digest FROM artifact WHERE tool = '{tool}'"),
    )?
    .into_iter()
    .next()
    .unwrap_or_default();
    let complete = artifact["complete"] == 1;
    let mut confidence = json!({"complete": complete, "partial": !complete,
        "missing_input": [], "stale_input": [], "unsupported_pattern": [], "required_inputs": []});
    for gap in query(
        config,
        &format!("SELECT kind, detail FROM artifact_gap WHERE tool = '{tool}'"),
    )? {
        let key = match gap["kind"].as_str() {
            Some("missing") => "missing_input",
            Some("stale") => "stale_input",
            Some("unsupported") => "unsupported_pattern",
            _ => "required_inputs",
        };
        if let Some(list) = confidence[key].as_array_mut() {
            list.push(gap["detail"].clone());
        }
    }
    let inputs = query(
        config,
        &format!("SELECT name, count, text FROM artifact_input WHERE tool = '{tool}'"),
    )?;
    for input in inputs {
        let value = if input["count"].is_null() {
            input["text"].clone()
        } else {
            input["count"].clone()
        };
        let name = input["name"].as_str().unwrap_or_default();
        let (group, name) = name.split_once('.').unwrap_or(("observed_inputs", name));
        if !confidence[group].is_object() {
            confidence[group] = json!({});
        }
        confidence[group][name] = value;
    }
    let records = query(
        config,
        &format!("SELECT * FROM {table} WHERE tool = '{tool}'"),
    )?;
    Ok(
        json!({"measurement_confidence": confidence, "records": records,
        "input_fingerprint": {"digest": artifact["input_digest"]}}),
    )
}
