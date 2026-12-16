//! A tool's evidence read back from lens.db through `rqlens query`:
//! completeness, gap reasons and rows, shaped like the former artifacts.
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub fn query(config: &Path, sql: &str) -> Result<Vec<Value>> {
    let mut command = crate::project::rqlens();
    command.args(["query", "--config"]).arg(config).arg(sql);
    let output = crate::project::expect(&mut command, true)?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// Every row of `table` that `tool` published.
pub fn tool_rows(config: &Path, table: &str, tool: &str) -> Result<Vec<Value>> {
    query(
        config,
        &format!("SELECT * FROM {table} WHERE tool = '{tool}'"),
    )
}

/// `{measurement_confidence: {complete, partial, <gap kind>: [...]}, records: [...]}`
/// for `tool`, with records taken from `table`.
pub fn document(config: &Path, tool: &str, table: &str) -> Result<Value> {
    let artifact = tool_rows(config, "artifact", tool)?
        .into_iter()
        .next()
        .unwrap_or_default();
    let complete = artifact["complete"] == 1;
    let mut confidence = json!({"complete": complete, "partial": !complete,
        "missing_input": [], "stale_input": [], "unsupported_pattern": [], "required_inputs": []});
    for gap in tool_rows(config, "artifact_gap", tool)? {
        let key = match gap["kind"].as_str() {
            Some("missing") => "missing_input",
            Some("stale") => "stale_input",
            Some("unsupported") => "unsupported_pattern",
            _ => "required_inputs",
        };
        confidence[key]
            .as_array_mut()
            .into_iter()
            .for_each(|list| list.push(gap["detail"].clone()));
    }
    for input in tool_rows(config, "artifact_input", tool)? {
        let name = input["name"].as_str().unwrap_or_default();
        let (group, name) = name.split_once('.').unwrap_or(("observed_inputs", name));
        if !confidence[group].is_object() {
            confidence[group] = json!({});
        }
        confidence[group][name] = match &input["count"] {
            Value::Null => input["text"].clone(),
            count => count.clone(),
        };
    }
    Ok(json!({
        "measurement_confidence": confidence,
        "records": tool_rows(config, table, tool)?,
        "input_fingerprint": {"digest": artifact["input_digest"]},
    }))
}

/// Practice checks rebuilt from lens.db in the shape tests inspect:
/// command/reason evidence, lint-profile selection and attached diagnostics.
pub fn practices(config: &Path) -> Result<Value> {
    let mut document = document(config, "practices", "practice_check")?;
    let selections = tool_rows(config, "lint_selection", "practices")?;
    let profile = |rule: &Value| -> Result<Value> {
        let selection = selections.iter().find(|row| row["rule_id"] == *rule);
        selection.map_or(Ok(Value::Null), |row| lint_profile(config, row))
    };
    let diagnostics = query(
        config,
        "SELECT * FROM finding WHERE tool = 'practices' AND code IS NOT NULL",
    )?;
    let records = document["records"].as_array_mut().into_iter().flatten();
    let mut checks = Vec::new();
    for (index, mut check) in records.map(Value::take).enumerate() {
        check["evidence"] = json!({
            "command": check["command"].as_str().map(|command| command.split_whitespace().collect::<Vec<_>>()),
            "reason": check["reason"],
        });
        let selected = profile(&check["rule_id"])?;
        if !selected.is_null() {
            check["lint_profile"] = selected;
        }
        check["diagnostics"] = Value::Array(observed_by(&diagnostics, index));
        checks.push(check);
    }
    Ok(
        json!({"checks": checks, "measurement_confidence": document["measurement_confidence"],
        "input_fingerprint": document["input_fingerprint"]}),
    )
}

/// The diagnostics whose observations name the check at `index`.
fn observed_by(diagnostics: &[Value], index: usize) -> Vec<Value> {
    let names_check = |detail: Value| {
        let observations = detail["observations"].as_array().cloned();
        let index = Some(index as u64);
        observations
            .into_iter()
            .flatten()
            .any(|observation| observation["check_index"].as_u64() == index)
    };
    let attached = diagnostics
        .iter()
        .filter(|finding| decode_detail(&finding["detail"]).is_some_and(names_check));
    attached.cloned().collect()
}

/// The lint profile a practice check ran under, from its `selection` row
/// and the profile's selected lints and authored overrides.
fn lint_profile(config: &Path, selection: &Value) -> Result<Value> {
    let flag = |value: &Value| value == &json!(1);
    let lints = tool_rows(config, "lint_selected", "practices")?;
    let selected = lints
        .iter()
        .filter(|lint| lint["profile_id"] == selection["profile_id"])
        .map(|lint| {
            json!({
                "name": lint["name"], "requested_level": lint["requested_level"],
                "default_level_observed": lint["default_level_observed"],
                "local_override_possible": flag(&lint["local_override_possible"]),
            })
        });
    let overrides = tool_rows(config, "lint_override", "practices")?;
    let records = overrides.iter().map(|record| {
        let lints = record["lints"].as_str().unwrap_or_default().split(',');
        json!({
            "path": record["path"], "line": record["line"], "column": record["column"], "level": record["level"],
            "lints": lints.filter(|lint| !lint.is_empty()).collect::<Vec<_>>(),
            "reason": record["reason"], "conditional": flag(&record["conditional"]),
        })
    });
    Ok(json!({
        "identity": {"id": selection["profile_id"], "version": selection["profile_version"]},
        "scope": {"target_selection": selection["target_selection"], "all_targets": flag(&selection["all_targets"])},
        "execution_attempted": flag(&selection["execution_attempted"]),
        "backend": {"versions": {"clippy_driver": {"stdout_tail": selection["clippy_version"]}}},
        "selected_lints": selected.collect::<Vec<_>>(),
        "local_overrides": {"effective_per_item_levels_known": false, "records": records.collect::<Vec<_>>()},
    }))
}

/// API documentation evidence rebuilt in the shape tests inspect: per-file
/// records with their findings (rule detail flattened, nulls omitted) and
/// per-file policy coverage.
pub fn api_health(config: &Path) -> Result<Value> {
    let mut document = document(config, "api-health", "api_documentation")?;
    let findings = findings(config, "api-health")?;
    let records = document["records"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .map(Value::take)
        .map(|mut record| {
            for key in ["is_crate_root", "crate_level_documentation"] {
                if !record[key].is_null() {
                    record[key] = json!(record[key] == json!(1));
                }
            }
            let own = findings
                .iter()
                .filter(|finding| finding["path"] == record["path"]);
            record["findings"] = Value::Array(own.cloned().collect());
            record
        })
        .collect::<Vec<_>>();
    let files = tool_rows(config, "api_coverage_file", "api-health")?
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
    Ok(tool_rows(config, "finding", tool)?
        .into_iter()
        .filter_map(|finding| match finding {
            Value::Object(mut fields) => {
                let detail = fields.remove("detail");
                fields.retain(|_, value| !value.is_null());
                if let Some(Value::Object(detail)) = detail.as_ref().and_then(decode_detail) {
                    for (key, value) in detail {
                        fields.entry(key).or_insert(value);
                    }
                }
                Some(Value::Object(fields))
            }
            _ => None,
        })
        .collect())
}

fn decode_detail(detail: &Value) -> Option<Value> {
    serde_json::from_str(detail.as_str()?).ok()
}
