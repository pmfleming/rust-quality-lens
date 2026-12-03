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
    visit(value, &mut Anchors::new(config));
}

pub(crate) fn normalize_records(config: &LensConfig, records: &mut [Value]) {
    let mut anchors = Anchors::new(config);
    for record in records {
        visit(record, &mut anchors);
    }
}

/// Identifies every object with a `rule_id`, at any depth.
fn visit(value: &mut Value, anchors: &mut Anchors<'_>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| visit(item, anchors)),
        Value::Object(item) => {
            if let Some(rule) = item.get("rule_id").and_then(Value::as_str) {
                let text = |key: &str| item.get(key).and_then(Value::as_str);
                let fallback = text("message").or_else(|| text("title")).unwrap_or(rule);
                let line = item.get("line").and_then(Value::as_u64);
                let line = line.and_then(|line| usize::try_from(line).ok());
                let id = anchors.id(rule, text("path").unwrap_or(""), line, fallback);
                item.insert("id".into(), json!(id));
                item.insert("identity_version".into(), json!(IDENTITY_VERSION));
            }
            item.values_mut().for_each(|child| visit(child, anchors));
        }
        _ => {}
    }
}

/// Assigns stable source-anchor identities to typed findings.
pub(crate) fn identify(config: &LensConfig, findings: &mut [crate::schema::Finding]) {
    let mut anchors = Anchors::new(config);
    for finding in findings {
        let path = finding.path.clone().unwrap_or_default();
        let line = finding.line.and_then(|line| usize::try_from(line).ok());
        finding.id = anchors.id(&finding.rule_id, &path, line, &finding.message);
        finding.identity_version = IDENTITY_VERSION.into();
    }
}

const IDENTITY_VERSION: &str = "source-anchor-v1";

/// Source-anchor identities: the rule, the path and the text of the reported
/// line (or a fallback such as the message), so identities survive line
/// shifts, plus an occurrence counter that keeps repeats distinct.
struct Anchors<'a> {
    root: &'a std::path::Path,
    files: BTreeMap<String, Option<String>>,
    occurrences: BTreeMap<String, u64>,
}

impl<'a> Anchors<'a> {
    fn new(config: &'a LensConfig) -> Self {
        Self {
            root: &config.project_root,
            files: BTreeMap::new(),
            occurrences: BTreeMap::new(),
        }
    }

    fn id(&mut self, rule: &str, path: &str, line: Option<usize>, fallback: &str) -> String {
        let root = self.root;
        let line_text = line.and_then(|line| {
            let text = self
                .files
                .entry(path.to_string())
                .or_insert_with(|| fs::read_to_string(root.join(path)).ok());
            let text = text.as_deref()?;
            text.lines().nth(line.saturating_sub(1)).map(str::to_string)
        });
        let anchor = line_text.as_deref().unwrap_or(fallback);
        let anchor = anchor.split_whitespace().collect::<Vec<_>>().join(" ");
        let subject = format!("rust-quality-lens\0{rule}\0{path}\0{anchor}");
        let occurrence = self.occurrences.entry(subject.clone()).or_default();
        *occurrence += 1;
        format!("rqlens:{}:{occurrence}", crate::util::stable_hash(&subject))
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
