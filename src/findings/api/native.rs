//! Validation of the native file-count capability, not a second detector.
use super::{DOCS_RULE, DOCS_UNIT};
use crate::config::LensConfig;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn unavailability(config: &LensConfig, document: &Value) -> Option<String> {
    let Some(files) = coverage_files(document) else {
        return Some(
            "native model-v2 production documentation coverage/inventory unavailable or incomplete"
                .into(),
        );
    };
    let rule = config.policy.rules.get(DOCS_RULE);
    files
        .iter()
        .filter(|file| file["status"] != "out-of-scope")
        .filter(|file| {
            rule.is_none_or(|rule| {
                rule.includes(file["path"].as_str(), file["package_name"].as_str())
            })
        })
        .find_map(|file| file_unavailability(document, file))
}

fn coverage_files(document: &Value) -> Option<&Vec<Value>> {
    let coverage = &document["api_policy_coverage"];
    if !supported_header(coverage) {
        return None;
    }
    let files = coverage["files"]
        .as_array()
        .filter(|files| !files.is_empty())?;
    valid_inventory(coverage, files).then_some(files)
}
fn supported_header(coverage: &Value) -> bool {
    coverage["contract_digest"] == super::contract_digest()
        && coverage["model_version"] == 1
        && coverage["documentation_model_version"] == 2
        && coverage["counting_unit"] == DOCS_UNIT
        && coverage["inventory_complete"] == true
}
fn valid_inventory(coverage: &Value, files: &[Value]) -> bool {
    let Some(source_files) = coverage["source_files"].as_array() else {
        return false;
    };
    let paths = files
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect::<BTreeSet<_>>();
    let expected = source_files
        .iter()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    source_files.len() == files.len()
        && coverage["source_file_count"].as_u64() == Some(files.len() as u64)
        && paths.len() == files.len()
        && expected.len() == source_files.len()
        && paths == expected
        && files.iter().all(valid_exclusion)
}
fn valid_exclusion(file: &Value) -> bool {
    file["status"] != "out-of-scope"
        || file["hidden_ancestry"] == true
        || file["test_scope"] == true
}

fn file_unavailability(document: &Value, file: &Value) -> Option<String> {
    if !complete_file(file) {
        return Some(format!(
            "{}: {}",
            file["path"].as_str().unwrap_or("unknown source"),
            file["reason"]
                .as_str()
                .unwrap_or("documentation evaluation unsupported")
        ));
    }
    if !projection_consistent(document, file) {
        return Some(
            "native documentation finding/counting-unit projection is missing or inconsistent"
                .into(),
        );
    }
    None
}
fn complete_file(file: &Value) -> bool {
    file["status"] == "complete"
        && file["path"].is_string()
        && file["package_name"].is_string()
        && file["is_crate_root"].is_boolean()
        && file["missing_crate_documentation"].is_boolean()
        && consistent_totals(file)
}
fn consistent_totals(file: &Value) -> bool {
    let (Some(total), Some(documented), Some(missing)) = (
        file["public_item_count"].as_u64(),
        file["documented_public_item_count"].as_u64(),
        file["missing_public_item_count"].as_u64(),
    ) else {
        return false;
    };
    documented <= total && missing == total - documented
}

fn projection_consistent(document: &Value, file: &Value) -> bool {
    let positives = document["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["path"] == file["path"])
        .flat_map(|row| row["findings"].as_array().into_iter().flatten())
        .filter(|finding| finding["rule_id"] == DOCS_RULE)
        .collect::<Vec<_>>();
    let expected = file["missing_public_item_count"].as_u64().unwrap_or(0) > 0
        || file["missing_crate_documentation"] == true;
    positives.len() == usize::from(expected)
        && positives
            .iter()
            .all(|finding| same_obligation(finding, file))
}
fn same_obligation(finding: &Value, file: &Value) -> bool {
    finding["counting_unit"] == DOCS_UNIT
        && finding.get("line").is_none()
        && finding["path"] == file["path"]
        && finding["package_name"] == file["package_name"]
        && finding["missing_public_item_count"] == file["missing_public_item_count"]
        && finding["missing_crate_documentation"] == file["missing_crate_documentation"]
}
