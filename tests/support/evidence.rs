#![allow(dead_code, reason = "shared by test crates that each use a subset")]
//! A tool's evidence read back from lens.db through `rqlens query`:
//! completeness, gap reasons and rows, shaped like the former artifacts.
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

pub fn query(config: &Path, sql: &str) -> Result<Vec<Value>> {
    let output = Command::new(env!("CARGO_BIN_EXE_rqlens"))
        .env("RQLENS_RUNS_DB", "off")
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

/// Practice checks rebuilt from lens.db in the shape tests inspect:
/// command/reason evidence, lint-profile selection and attached diagnostics.
pub fn practices(config: &Path) -> Result<Value> {
    let document = document(config, "practices", "practice_check")?;
    let flag = |value: &Value| value == &json!(1);
    let selections = query(
        config,
        "SELECT * FROM lint_selection WHERE tool = 'practices'",
    )?;
    let lints = query(
        config,
        "SELECT * FROM lint_selected WHERE tool = 'practices'",
    )?;
    let overrides = query(
        config,
        "SELECT * FROM lint_override WHERE tool = 'practices'",
    )?;
    let diagnostics = query(
        config,
        "SELECT * FROM finding WHERE tool = 'practices' AND code IS NOT NULL",
    )?;
    let mut checks = Vec::new();
    for (index, row) in document["records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let mut check = row.clone();
        check["evidence"] = json!({
            "command": row["command"].as_str().map(|command| command.split_whitespace().collect::<Vec<_>>()),
            "reason": row["reason"],
        });
        if let Some(selection) = selections
            .iter()
            .find(|selection| selection["rule_id"] == row["rule_id"])
        {
            check["lint_profile"] = json!({
                "identity": {"id": selection["profile_id"], "version": selection["profile_version"]},
                "scope": {"target_selection": selection["target_selection"], "all_targets": flag(&selection["all_targets"])},
                "execution_attempted": flag(&selection["execution_attempted"]),
                "backend": {"versions": {"clippy_driver": {"stdout_tail": selection["clippy_version"]}}},
                "selected_lints": lints.iter().filter(|lint| lint["profile_id"] == selection["profile_id"]).map(|lint| json!({
                    "name": lint["name"], "requested_level": lint["requested_level"],
                    "default_level_observed": lint["default_level_observed"],
                    "local_override_possible": flag(&lint["local_override_possible"]),
                })).collect::<Vec<_>>(),
                "local_overrides": {"effective_per_item_levels_known": false, "records": overrides.iter().map(|record| json!({
                    "path": record["path"], "line": record["line"], "column": record["column"], "level": record["level"],
                    "lints": record["lints"].as_str().unwrap_or_default().split(',').filter(|lint| !lint.is_empty()).collect::<Vec<_>>(),
                    "reason": record["reason"], "conditional": flag(&record["conditional"]),
                })).collect::<Vec<_>>()},
            });
        }
        check["diagnostics"] = Value::Array(
            diagnostics
                .iter()
                .filter(|finding| {
                    finding["detail"]
                        .as_str()
                        .and_then(|detail| serde_json::from_str::<Value>(detail).ok())
                        .and_then(|detail| detail["observations"].as_array().cloned())
                        .is_some_and(|observations| {
                            observations
                                .iter()
                                .any(|observation| observation["check_index"] == json!(index))
                        })
                })
                .cloned()
                .collect(),
        );
        checks.push(check);
    }
    Ok(
        json!({"checks": checks, "measurement_confidence": document["measurement_confidence"],
        "input_fingerprint": document["input_fingerprint"]}),
    )
}

/// API documentation evidence rebuilt in the shape tests inspect: per-file
/// records with their findings (rule detail flattened, nulls omitted) and
/// per-file policy coverage.
pub fn api_health(config: &Path) -> Result<Value> {
    let document = document(config, "api-health", "api_documentation")?;
    let findings = findings(config, "api-health")?;
    let records = document["records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut record| {
            for key in ["is_crate_root", "crate_level_documentation"] {
                if !record[key].is_null() {
                    record[key] = json!(record[key] == json!(1));
                }
            }
            record["findings"] = Value::Array(
                findings
                    .iter()
                    .filter(|finding| finding["path"] == record["path"])
                    .cloned()
                    .collect(),
            );
            record
        })
        .collect::<Vec<_>>();
    let files = query(
        config,
        "SELECT * FROM api_coverage_file WHERE tool = 'api-health'",
    )?
    .into_iter()
    .map(|mut file| {
        let roots = file["cargo_root_count"].as_u64().unwrap_or_default();
        file["cargo_roots"] = Value::Array((0..roots).map(|_| json!({})).collect());
        for key in ["test_scope", "hidden_ancestry", "ambiguous_mount"] {
            file[key] = json!(file[key] == json!(1));
        }
        file
    })
    .collect::<Vec<_>>();
    Ok(json!({
        "measurement_confidence": document["measurement_confidence"],
        "input_fingerprint": document["input_fingerprint"],
        "records": records,
        "api_policy_coverage": {"files": files},
    }))
}

/// A tool's findings with their display detail flattened in and nulls omitted.
pub fn findings(config: &Path, tool: &str) -> Result<Vec<Value>> {
    Ok(query(
        config,
        &format!("SELECT * FROM finding WHERE tool = '{tool}'"),
    )?
    .into_iter()
    .map(|finding| {
        let mut flat = serde_json::Map::new();
        if let Some(object) = finding.as_object() {
            for (key, value) in object {
                if key != "detail" && !value.is_null() {
                    flat.insert(key.clone(), value.clone());
                }
            }
        }
        if let Some(Value::Object(detail)) = finding["detail"]
            .as_str()
            .and_then(|detail| serde_json::from_str::<Value>(detail).ok())
        {
            for (key, value) in detail {
                flat.entry(key).or_insert(value);
            }
        }
        Value::Object(flat)
    })
    .collect())
}
