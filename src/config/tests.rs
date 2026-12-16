use super::policy::PolicyRule;
use super::{BuildMacros, PolicyConfig, PolicyRuleLevel, PolicyWaiver, RawConfig};
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn policy_waivers_are_scoped_and_time_bounded() {
    let policy = PolicyConfig {
        rules: BTreeMap::new(),
        waivers: vec![
            PolicyWaiver {
                rule_id: "rust.project.license".to_string(),
                path: None,
                reason: "decision pending".to_string(),
                owner: "maintainers".to_string(),
                expires: "2099-12-31".to_string(),
            },
            PolicyWaiver {
                rule_id: "rust.reliability.unwrap".to_string(),
                path: Some("src/generated/**".to_string()),
                reason: "generated code".to_string(),
                owner: "codegen-team".to_string(),
                expires: "2000-01-01".to_string(),
            },
        ],
    };
    assert!(policy.active_waiver("rust.project.license", None).is_some());
    assert!(
        policy
            .active_waiver("rust.reliability.unwrap", Some("src/generated/model.rs"))
            .is_none()
    );
    assert_eq!(policy.expired_waivers().len(), 1);
    let rule = PolicyRule {
        level: PolicyRuleLevel::Error,
        max: 0,
        exclude_paths: vec!["src/generated/**".to_string()],
        exclude_packages: vec!["generated-bindings".to_string()],
    };
    assert!(!rule.includes(Some("src/generated/model.rs"), Some("application")));
    assert!(rule.includes(Some("src/generated_code.rs"), Some("application")));
    assert!(!rule.includes(Some("src/lib.rs"), Some("generated-bindings")));
    assert!(rule.includes(Some("src/lib.rs"), Some("application")));
}

#[test]
fn configuration_accepts_supported_toml_but_rejects_unknown_fields() -> anyhow::Result<()> {
    for text in [
        "audti = true\n",
        "[verification]\nworkspace = true\naudti = true\n",
        "[policy.rules.unwrap]\nmax = 0\nexclude_path = [\"generated/**\"]\n",
    ] {
        assert!(toml::from_str::<RawConfig>(text).is_err(), "{text}");
    }
    let config = toml::from_str::<RawConfig>(
        r#"
project_name = "toml-1.1"
verification = {
workspace = true,
all_targets = false,
}
"#,
    )?;
    let Some(verification) = config.verification else {
        anyhow::bail!("verification table was not deserialized");
    };
    assert!(verification.workspace);
    assert!(!verification.all_targets);
    Ok(())
}

/// `false` and `true` keep their meaning and spelling; `"heavy"` builds
/// only in heavy passes; anything else is rejected.
#[test]
fn build_macros_reads_false_true_and_heavy() -> anyhow::Result<()> {
    for (written, value, light, heavy) in [
        (json!(false), BuildMacros::Never, false, false),
        (json!(true), BuildMacros::Always, true, true),
        (json!("heavy"), BuildMacros::Heavy, false, true),
    ] {
        let read: BuildMacros = serde_json::from_value(written.clone())?;
        assert_eq!(read, value);
        assert_eq!(serde_json::to_value(read)?, written);
        assert_eq!((read.in_pass(false), read.in_pass(true)), (light, heavy));
    }
    assert!(serde_json::from_value::<BuildMacros>(json!("enforce")).is_err());
    assert!(serde_json::from_value::<BuildMacros>(json!(1)).is_err());
    Ok(())
}
