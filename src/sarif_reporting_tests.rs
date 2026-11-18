use super::add_findings;
use crate::config::PolicyWaiver;
use crate::schema::Finding;
use crate::test_support::source_project;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
fn common_report_cases_preserve_disposition_and_waivers() -> Result<()> {
    let (_root, mut config) = source_project(None)?;
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../contracts/reporting-cases.json"))?;
    for case in cases {
        let mut value = case.clone();
        value["rule_id"] = case["id"].clone();
        value["message"] = json!("fixture");
        if case["suppressed"] == true {
            config.policy.waivers.push(PolicyWaiver {
                rule_id: case["id"].as_str().context("case ID")?.into(),
                path: None,
                reason: "fixture waiver".into(),
                owner: "test".into(),
                expires: "2099-01-01".into(),
            });
        }
        let finding = Finding::from_value(&value);
        let mut results = Vec::new();
        add_findings(
            &config,
            std::slice::from_ref(&finding),
            &mut BTreeMap::new(),
            &mut results,
        );
        assert_eq!(results[0]["level"], case["expected_level"]);
        assert_eq!(
            finding.level(),
            case["expected_level"].as_str().context("expected level")?
        );
        assert_eq!(
            results[0].get("suppressions").is_some(),
            case["suppressed"] == true
        );
        for status in ["unavailable", "timed-out", "incomplete", "failed_execution"] {
            let unavailable = Finding {
                status: Some(status.into()),
                ..finding.clone()
            };
            let mut results = Vec::new();
            add_findings(
                &config,
                std::slice::from_ref(&unavailable),
                &mut BTreeMap::new(),
                &mut results,
            );
            assert!(results[0].get("suppressions").is_none());
            assert!(!unavailable.waivable());
        }
    }
    Ok(())
}
