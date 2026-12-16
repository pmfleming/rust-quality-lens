//! Static reliability and safety findings from syntax facts.
use std::path::Path;

use crate::facts::{FileFacts, QualityFindingFact, RunContext};
use crate::measurement::{Produced, Rows};
use crate::schema::Finding;
use crate::util::project_relative_path;

pub(super) fn produce(root: &Path, context: &RunContext) -> Produced {
    let mut findings = context
        .source_facts
        .iter()
        .filter(|fact| fact.parse_status == "ok")
        .flat_map(|fact| {
            let path = project_relative_path(root, &fact.path);
            let path_is_test = is_test_path(&path) || is_test_module(&fact.module_key);
            let findings = fact.items.quality_findings.iter();
            findings.map(move |finding| finding_row(fact, &path, path_is_test, finding))
        })
        .collect::<Vec<_>>();
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.rule_id).cmp(&(&right.path, right.line, &right.rule_id))
    });
    crate::findings::identify(root, &mut findings);
    let mut rows = Rows::default();
    rows.add(findings);
    Produced::rows(rows)
}

/// One finding of `fact`'s file at `path`; findings in test code are advisory.
fn finding_row(
    fact: &FileFacts,
    path: &str,
    path_is_test: bool,
    finding: &QualityFindingFact,
) -> Finding {
    let test_code = path_is_test || finding.test_code;
    let severity = if test_code {
        "advisory"
    } else if finding.rule_id.starts_with("rust.safety.") {
        "error"
    } else {
        "warning"
    };
    Finding {
        rule_id: finding.rule_id.clone(),
        message: finding.message.clone(),
        severity: severity.into(),
        category: Some("static-finding".into()),
        kind: Some(finding.kind.clone()),
        scope: Some(if test_code { "test" } else { "production" }.into()),
        path: Some(path.into()),
        line: i64::try_from(finding.line).ok(),
        package_name: Some(fact.package_name.clone()),
        target_name: Some(fact.target_name.clone()),
        module_key: Some(fact.module_key.clone()),
        help_uri: Some(rule_source(&finding.rule_id).into()),
        counting_unit: crate::findings::counting_unit(&finding.rule_id),
        // Advisory test-code findings stay visible but outside policy.
        policy_selected: !test_code,
        ..Finding::default()
    }
}

fn is_test_path(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("tests/")
        || path.contains("/tests/")
        || path.starts_with("benches/")
        || path.starts_with("examples/")
        || file == "tests.rs"
        || file == "test.rs"
        || file.ends_with("_tests.rs")
}

fn is_test_module(module: &str) -> bool {
    module
        .split("::")
        .any(|component| matches!(component, "test" | "tests") || component.ends_with("_tests"))
}

fn rule_source(rule_id: &str) -> &'static str {
    if rule_id.starts_with("rust.safety.") {
        "https://doc.rust-lang.org/nomicon/"
    } else {
        "https://rust-lang.github.io/rust-clippy/master/index.html"
    }
}
