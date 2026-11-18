//! Static reliability and safety findings from syntax facts.
use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{Produced, Rows};
use crate::schema::Finding;
use crate::util::project_relative_path;

pub(super) fn produce(config: &LensConfig, context: &RunContext) -> Produced {
    let mut findings = context
        .source_facts
        .iter()
        .filter(|fact| fact.parse_status == "ok")
        .flat_map(|fact| {
            let path = project_relative_path(&config.project_root, &fact.path);
            let path_is_test = is_test_path(&path) || is_test_module(&fact.module_key);
            fact.items.quality_findings.iter().map(move |finding| {
                let test_code = path_is_test || finding.test_code;
                let safety = finding.rule_id.starts_with("rust.safety.");
                let severity = if test_code {
                    "advisory"
                } else if safety {
                    "error"
                } else {
                    "warning"
                };
                Finding {
                    id: String::new(),
                    identity_version: String::new(),
                    rule_id: finding.rule_id.clone(),
                    message: finding.message.clone(),
                    severity: severity.into(),
                    disposition: None,
                    status: None,
                    category: Some("static-finding".into()),
                    kind: Some(finding.kind.clone()),
                    scope: Some(if test_code { "test" } else { "production" }.into()),
                    path: Some(path.clone()),
                    line: i64::try_from(finding.line).ok(),
                    column: None,
                    package_name: Some(fact.package_name.clone()),
                    target_name: Some(fact.target_name.clone()),
                    module_key: Some(fact.module_key.clone()),
                    help_uri: Some(rule_source(&finding.rule_id).into()),
                    counting_unit: crate::findings::counting_unit(&finding.rule_id),
                    code: None,
                    // Advisory test-code findings stay visible but outside policy.
                    policy_selected: !test_code,
                    detail: None,
                }
            })
        })
        .collect::<Vec<_>>();
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.rule_id).cmp(&(&right.path, right.line, &right.rule_id))
    });
    crate::findings::identify(config, &mut findings);
    let mut rows = Rows::default();
    rows.add(findings);
    Produced::rows(rows)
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
