//! Stable source anchors shared by artifacts, review and exporters.
pub(crate) mod api;
pub(crate) mod practices;
pub(crate) mod rows;
use crate::config::LensConfig;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

pub(crate) fn counting_unit(rule: &str) -> Option<String> {
    if rule == crate::design_review::RULE {
        Some(crate::design_review::UNIT.into())
    } else {
        api::counting_unit(rule)
    }
}

/// The findings in a document producer's output: API health nests them in
/// its per-file records, the others list them under `data.findings`.
pub(crate) fn source(config: &LensConfig, tool: &str, document: &Value) -> Vec<Value> {
    let mut rows = match tool {
        "api-health" => document["records"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|record| record["findings"].as_array().into_iter().flatten())
            .cloned()
            .collect(),
        _ => document["data"]["findings"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    };
    normalize_records(config, &mut rows);
    policy_context(config, &mut rows);
    rows
}

pub(crate) fn policy_context(config: &LensConfig, rows: &mut [Value]) {
    for row in rows {
        row["policy_selected"] = json!(true);
        row["policy_scope"] = Value::Null;
        if let Some(rule) = row["rule_id"]
            .as_str()
            .and_then(|id| config.policy.rules.get(id))
        {
            row["policy_scope"] = json!({"included": rule.includes(row["path"].as_str(), row["package_name"].as_str()), "configuration": rule});
        }
    }
}

pub(crate) fn normalize(config: &LensConfig, value: &mut Value) {
    visit(config, value, &mut BTreeMap::new());
}

pub(crate) fn normalize_records(config: &LensConfig, records: &mut [Value]) {
    let mut occurrences = BTreeMap::new();
    for record in records {
        visit(config, record, &mut occurrences);
    }
}

fn visit(config: &LensConfig, value: &mut Value, occurrences: &mut BTreeMap<String, u64>) {
    match value {
        Value::Array(items) => {
            for item in items {
                visit(config, item, occurrences);
            }
        }
        Value::Object(item) => {
            if let Some(rule) = item
                .get("rule_id")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                let path = item.get("path").and_then(Value::as_str).unwrap_or("");
                let line = item.get("line").and_then(Value::as_u64);
                let anchor = line
                    .and_then(|line| usize::try_from(line).ok())
                    .and_then(|line| {
                        fs::read_to_string(config.project_root.join(path))
                            .ok()
                            .and_then(|text| {
                                text.lines().nth(line.saturating_sub(1)).map(str::to_string)
                            })
                    })
                    .unwrap_or_else(|| {
                        item.get("message")
                            .or_else(|| item.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or(&rule)
                            .to_string()
                    });
                let anchor = anchor.split_whitespace().collect::<Vec<_>>().join(" ");
                let subject = format!("rust-quality-lens\0{rule}\0{path}\0{anchor}");
                let occurrence = occurrences.entry(subject.clone()).or_default();
                *occurrence += 1;
                item.insert(
                    "id".into(),
                    json!(format!(
                        "rqlens:{}:{}",
                        crate::util::stable_hash(&subject),
                        occurrence
                    )),
                );
                item.insert("identity_version".into(), json!("source-anchor-v1"));
            }
            for child in item.values_mut() {
                visit(config, child, occurrences);
            }
        }
        _ => {}
    }
}

/// Assigns stable source-anchor identities to typed findings: the rule, path
/// and the text of the reported line (or the message), plus an occurrence
/// counter, so identities survive line shifts.
pub(crate) fn identify(config: &LensConfig, findings: &mut [crate::schema::Finding]) {
    let mut occurrences = BTreeMap::<String, u64>::new();
    let mut files = BTreeMap::<String, Option<String>>::new();
    for finding in findings {
        let path = finding.path.clone().unwrap_or_default();
        let line_text = finding
            .line
            .and_then(|line| usize::try_from(line).ok())
            .and_then(|line| {
                files
                    .entry(path.clone())
                    .or_insert_with(|| fs::read_to_string(config.project_root.join(&path)).ok())
                    .as_deref()
                    .and_then(|text| text.lines().nth(line.saturating_sub(1)).map(str::to_string))
            });
        let anchor = line_text.unwrap_or_else(|| finding.message.clone());
        let anchor = anchor.split_whitespace().collect::<Vec<_>>().join(" ");
        let subject = format!("rust-quality-lens\0{}\0{path}\0{anchor}", finding.rule_id);
        let occurrence = occurrences.entry(subject.clone()).or_default();
        *occurrence += 1;
        finding.id = format!(
            "rqlens:{}:{}",
            crate::util::stable_hash(&subject),
            occurrence
        );
        finding.identity_version = "source-anchor-v1".into();
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;
    use crate::test_support::source_project;
    use serde_json::json;
    use std::fs;
    #[test]
    fn identity_survives_line_shifts_and_distinguishes_occurrences() -> anyhow::Result<()> {
        let (root, config) = source_project(Some("fn f() { panic!(); }\nfn f() { panic!(); }\n"))?;
        let file = root.path().join("src/lib.rs");
        let finding = |line| json!({"rule_id": "rust.panic", "path": "src/lib.rs", "line": line});
        let mut before = json!([finding(1), finding(2)]);
        normalize(&config, &mut before);
        assert_ne!(before[0]["id"], before[1]["id"]);
        fs::write(
            file,
            "// moved\nfn f() { panic!(); }\nfn f() { panic!(); }\n",
        )?;
        let mut after = json!([finding(2), finding(3)]);
        normalize(&config, &mut after);
        assert_eq!(before[0]["id"], after[0]["id"]);
        assert_eq!(before[1]["id"], after[1]["id"]);
        Ok(())
    }
}
