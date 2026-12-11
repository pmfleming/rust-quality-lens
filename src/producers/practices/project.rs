//! Project metadata evidence: the manifest fields, files and MSRV a published
//! crate is expected to declare.
use crate::command_runner::{CommandRequest, CommandStatus, run};
use crate::{config::LensConfig, toolchain::parse_version as parse_rust_version};
use serde_json::{Value, json};
use std::fs;

pub(super) fn project_evidence(config: &LensConfig) -> Vec<Value> {
    let manifest = fs::read_to_string(config.project_root.join("Cargo.toml"))
        .ok()
        .and_then(|contents| toml::from_str::<toml::Value>(&contents).ok());
    let has = |key: &str| {
        manifest
            .as_ref()
            .and_then(|manifest| effective_package_value(manifest, key))
            .is_some()
    };
    let files = |names: &[&str]| {
        names
            .iter()
            .any(|name| config.project_root.join(name).is_file())
    };
    let mut evidence = vec![
        evidence_check(
            "rust.project.msrv-declared",
            "Minimum supported Rust version is declared",
            has("rust-version"),
            "https://doc.rust-lang.org/cargo/reference/rust-version.html",
        ),
        evidence_check(
            "rust.project.license",
            "License metadata and text are present",
            (has("license") || has("license-file"))
                && files(&["LICENSE", "LICENSE.md", "LICENSE-MIT", "LICENSE-APACHE"]),
            "https://doc.rust-lang.org/cargo/reference/manifest.html#the-license-and-license-file-fields",
        ),
        evidence_check(
            "rust.project.repository",
            "Cargo package repository metadata is present",
            has("repository"),
            "https://doc.rust-lang.org/cargo/reference/manifest.html#the-repository-field",
        ),
        evidence_check(
            "rust.project.contributing",
            "Contribution instructions are present",
            files(&["CONTRIBUTING.md", ".github/CONTRIBUTING.md"]),
            "https://rustc-dev-guide.rust-lang.org/getting-started.html",
        ),
        evidence_check(
            "rust.project.code-of-conduct",
            "A code of conduct is present",
            files(&["CODE_OF_CONDUCT.md", ".github/CODE_OF_CONDUCT.md"]),
            "https://www.rust-lang.org/policies/code-of-conduct",
        ),
        evidence_check(
            "rust.project.toolchain-policy",
            "A Rust toolchain file is present",
            files(&["rust-toolchain.toml", "rust-toolchain"]),
            "https://rust-lang.github.io/rustup/overrides.html#the-toolchain-file",
        ),
        evidence_check(
            "rust.project.security-policy",
            "Security reporting instructions are present",
            files(&["SECURITY.md", ".github/SECURITY.md"]),
            "https://www.rust-lang.org/policies/security",
        ),
        evidence_check(
            "rust.project.changelog",
            "A changelog is present",
            files(&["CHANGELOG.md", "CHANGES.md"]),
            "https://keepachangelog.com/",
        ),
    ];
    evidence.insert(1, msrv_dependency_check(config, manifest.as_ref()));
    evidence
}

pub(super) fn effective_package_value<'a>(
    manifest: &'a toml::Value,
    key: &str,
) -> Option<&'a toml::Value> {
    let package_value = manifest.get("package").and_then(|package| package.get(key));
    let inherited = package_value
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true);
    if package_value.is_some() && !inherited {
        return package_value;
    }
    manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("package"))
        .and_then(|package| package.get(key))
        .or(package_value)
}

pub(super) fn msrv_dependency_check(config: &LensConfig, manifest: Option<&toml::Value>) -> Value {
    let declared = manifest
        .and_then(|manifest| effective_package_value(manifest, "rust-version"))
        .and_then(toml::Value::as_str);
    let Some(declared) = declared else {
        return skipped_check(
            "rust.project.msrv-compatible",
            "Selected dependencies support the declared Rust version",
            "rust-version is not declared",
            "https://doc.rust-lang.org/cargo/reference/rust-version.html",
        );
    };
    let metadata = match offline_metadata(config) {
        Ok(metadata) => metadata,
        Err(unavailable) => return *unavailable,
    };
    let maximum = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|package| {
            Some((
                parse_rust_version(package["rust_version"].as_str()?)?,
                package["name"].as_str()?.to_string(),
            ))
        })
        .max_by_key(|(version, _)| *version);
    let declared_version = parse_rust_version(declared);
    let compatible = declared_version
        .zip(maximum.as_ref().map(|(version, _)| *version))
        .is_some_and(|(declared, required)| declared >= required);
    json!({
        "rule_id": "rust.project.msrv-compatible",
        "title": "Selected dependencies support the declared Rust version",
        "category": "static-finding",
        "severity": "warning",
        "status": if compatible { "passed" } else { "failed" },
        "source": "https://doc.rust-lang.org/cargo/reference/rust-version.html",
        "evidence": {
            "declared_rust_version": declared,
            "maximum_selected_dependency_rust_version": maximum.as_ref().map(|(version, _)| format_rust_version(*version)),
            "maximum_dependency": maximum.map(|(_, package)| package),
        },
    })
}

/// `cargo metadata --offline` with default features: the configuration's
/// when it was read the same way, otherwise run here. A failure is the
/// check's unavailable outcome.
fn offline_metadata(config: &LensConfig) -> Result<Value, Box<Value>> {
    let timeout = std::time::Duration::from_secs(config.verification.timeout_seconds);
    if let Some(metadata) = config.metadata_as_if_run(true, &[], timeout) {
        return Ok(metadata.clone());
    }
    let arguments = ["metadata", "--format-version", "1", "--offline"]
        .map(str::to_string)
        .to_vec();
    let outcome = run(CommandRequest::in_project(config, "cargo", &arguments));
    if outcome.status != CommandStatus::Passed {
        return Err(Box::new(json!({
            "rule_id": "rust.project.msrv-compatible",
            "title": "Selected dependencies support the declared Rust version",
            "category": "verified-gate",
            "severity": "warning",
            "status": "unavailable",
            "source": "https://doc.rust-lang.org/cargo/reference/rust-version.html",
            "evidence": outcome,
        })));
    }
    Ok(serde_json::from_str::<Value>(&outcome.stdout).unwrap_or_else(|_| json!({})))
}

pub(super) fn format_rust_version(version: (u64, u64, u64)) -> String {
    format!("{}.{}.{}", version.0, version.1, version.2)
}

pub(super) fn evidence_check(rule_id: &str, title: &str, present: bool, source: &str) -> Value {
    json!({
        "rule_id": rule_id,
        "title": title,
        "category": "static-finding",
        "severity": "warning",
        "status": if present { "passed" } else { "failed" },
        "source": source,
        "evidence": {"present": present},
    })
}

pub(super) fn skipped_check(rule_id: &str, title: &str, reason: &str, source: &str) -> Value {
    json!({
        "rule_id": rule_id,
        "title": title,
        "category": "verified-gate",
        "severity": "warning",
        "status": "skipped",
        "source": source,
        "evidence": {"reason": reason},
    })
}

#[cfg(test)]
mod tests {
    use super::{effective_package_value, format_rust_version, parse_rust_version};

    #[test]
    fn workspace_inherited_package_values_are_resolved() -> anyhow::Result<()> {
        assert!(parse_rust_version("1.100") > parse_rust_version("1.99.9"));
        assert_eq!(parse_rust_version("1.95"), Some((1, 95, 0)));
        assert_eq!(format_rust_version((1, 95, 0)), "1.95.0");
        assert_eq!(parse_rust_version("stable"), None);
        let manifest = toml::from_str::<toml::Value>(
            r#"
[workspace.package]
rust-version = "1.95"
license = "MIT"

[package]
name = "demo"
rust-version.workspace = true
license.workspace = true
repository = "https://example.invalid/demo"
"#,
        )?;
        assert_eq!(
            effective_package_value(&manifest, "rust-version").and_then(toml::Value::as_str),
            Some("1.95")
        );
        assert_eq!(
            effective_package_value(&manifest, "license").and_then(toml::Value::as_str),
            Some("MIT")
        );
        assert_eq!(
            effective_package_value(&manifest, "repository").and_then(toml::Value::as_str),
            Some("https://example.invalid/demo")
        );
        Ok(())
    }
}
