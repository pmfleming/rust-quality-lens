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

/// A package depending by path on a package of its own that no workspace
/// lists and that has no lockfile: loading the configuration writes the
/// lockfile Cargo would write there during the run, before any snapshot,
/// so the `cargo metadata` rust-analyzer later runs in that package changes
/// no input. An existing lockfile is left as it is.
#[test]
fn a_path_package_without_a_lockfile_gets_one_before_the_snapshot() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let write = |path: &str, text: &str| -> std::io::Result<()> {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(root.path()))?;
        std::fs::write(path, text)
    };
    let package = |name: &str| format!("[package]\nname = '{name}'\nversion = '0.1.0'\n");
    write(
        "Cargo.toml",
        &format!(
            "{}[dependencies]\ndep = {{ path = 'crates/dep' }}\nkept = {{ path = 'crates/kept' }}\n",
            package("root")
        ),
    )?;
    write("src/lib.rs", "pub fn value() -> u8 { dep::one() }\n")?;
    write("crates/dep/Cargo.toml", &package("dep"))?;
    write("crates/dep/src/lib.rs", "pub fn one() -> u8 { 1 }\n")?;
    write("crates/kept/Cargo.toml", &package("kept"))?;
    write("crates/kept/src/lib.rs", "")?;
    write("crates/kept/Cargo.lock", "# kept\n")?;
    write("rqlens.toml", "project_name = 'nested'\n")?;
    let config = super::LensConfig::load(Some(root.path().join("rqlens.toml")))?;
    let lockfile = root.path().join("crates/dep/Cargo.lock");
    assert!(lockfile.is_file(), "written while loading");
    let kept = std::fs::read_to_string(root.path().join("crates/kept/Cargo.lock"))?;
    assert_eq!(kept, "# kept\n", "an existing lockfile");
    let snapshot = crate::measurement::InputSnapshot::capture(&config);
    let analyzed = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--manifest-path",
        ])
        .arg(root.path().join("crates/dep/Cargo.toml"))
        .output()?;
    anyhow::ensure!(
        analyzed.status.success(),
        "cargo metadata in the path package"
    );
    snapshot.ensure_unchanged(&config, "after rust-analyzer's cargo metadata")
}
