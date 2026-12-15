//! Finite stable aliases for executed, explicitly enabled compiler diagnostics.
use crate::config::LensConfig;
use crate::lint_profiles::Profile;
use serde_json::{Value, json};

pub(crate) fn capabilities(profile: &Profile) -> Value {
    let registry = super::contracts();
    let rules = registry["profile_rules"]
        .as_object()
        .into_iter()
        .flat_map(|rules| rules.iter())
        .filter(|(_, mapping)| {
            profile
                .lints
                .iter()
                .any(|lint| Some(lint.as_str()) == mapping["lint"].as_str())
        })
        .filter(|(_, mapping)| {
            mapping["target_selection"]
                .as_str()
                .is_none_or(|scope| scope == profile.target_selection)
        })
        .map(|(id, mapping)| (id.clone(), mapping.clone()))
        .collect::<serde_json::Map<_, _>>();
    json!({"model_version": 1, "contract_digest": super::contract_digest(), "rules": rules, "negative_scope": "Only a successful complete selected invocation on the registry-tested stable backend establishes absence; local overrides remain effective."})
}

fn selected(document: &Value) -> Option<&Value> {
    let checks = document["data"]["checks"].as_array()?;
    let mut matching = checks
        .iter()
        .filter(|check| check["rule_id"] == "rust.official.clippy-profile");
    let check = matching.next()?;
    matching.next().is_none().then_some(check)
}

fn registered_profile(config: &LensConfig, rule: &str, check: &Value) -> Result<Profile, String> {
    let id = config
        .verification
        .lint_profile
        .as_deref()
        .ok_or("lint profile disabled")?;
    let registry = crate::lint_profiles::registry().map_err(|_| "lint registry unavailable")?;
    let profile = registry
        .select(id)
        .map_err(|_| "selected profile unsupported")?;
    let expected = capabilities(profile);
    let Some(mapping) = expected["rules"].get(rule) else {
        return Err(
            "stable rule lint is not enabled for the selected profile/target applicability".into(),
        );
    };
    if check["api_rule_capabilities"]["contract_digest"] != super::contract_digest()
        || check["api_rule_capabilities"]["model_version"] != 1
        || check["api_rule_capabilities"]["rules"][rule] != *mapping
    {
        return Err("explicit stable API lint capability absent or incompatible".into());
    }
    let meta = &check["lint_profile"];
    if meta["identity"] != registry.identity(profile)
        || meta["profile"] != json!(profile)
        || meta["scope"]["target_selection"] != profile.target_selection
        || meta["execution_attempted"] != true
    {
        return Err("matching profile identity/actual execution unavailable".into());
    }
    Ok(profile.clone())
}

fn eligibility(config: &LensConfig, rule: &str, check: &Value) -> Option<String> {
    let profile = match registered_profile(config, rule, check) {
        Ok(profile) => profile,
        Err(reason) => return Some(reason),
    };
    let meta = &check["lint_profile"];
    let command = std::iter::once("cargo".to_string())
        .chain(crate::lint_profiles::command_arguments(
            &config.verification,
            &profile,
        ))
        .collect::<Vec<_>>();
    if check["evidence"]["command"] != json!(command) || meta["planned_command"] != json!(command) {
        return Some("profile invocation differs from the supported explicit lint command".into());
    }
    if !matches!(check["status"].as_str(), Some("passed" | "failed"))
        || !backend_supported(
            meta,
            super::contracts()["profile_rules"][rule]["lint"]
                .as_str()
                .unwrap_or_default(),
        )
    {
        return Some("selected lint/tool execution or enablement evidence unavailable".into());
    }
    if meta["local_overrides"]["inventory_scope"]
        != "authored_lint_attributes_in_configured_source_roots"
        || !meta["local_overrides"]["records"].is_array()
        || !meta["scope"].is_object()
    {
        return Some("compiled scope/local override provenance absent".into());
    }
    None
}

fn lint_enabled(meta: &Value, lint: &str) -> bool {
    meta["selected_lints"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| {
            entry["name"] == lint
                && entry["requested_level"] == "warn"
                && entry["default_level_observed"]
                    .as_str()
                    .is_some_and(|level| ["allow", "warn", "deny", "forbid"].contains(&level))
        })
}
fn complete_probe(probe: &Value) -> bool {
    probe["status"] == "passed"
        && probe["exit_code"] == 0
        && probe["reason"].is_null()
        && probe["stdout_truncated"] == false
        && probe["stderr_truncated"] == false
}
fn backend_supported(meta: &Value, lint: &str) -> bool {
    complete_probe(&meta["backend"]["inventory"])
        && lint_enabled(meta, lint)
        && version_identities_supported(meta)
        && ["cargo_clippy", "clippy_driver", "rustc"]
            .iter()
            .all(|name| complete_probe(&meta["backend"]["versions"][name]))
}

fn version_identities_supported(meta: &Value) -> bool {
    let first_line = |name: &str| {
        meta["backend"]["versions"][name]["stdout_tail"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
    };
    let cargo = first_line("cargo_clippy");
    let driver = first_line("clippy_driver");
    let rustc = first_line("rustc");
    cargo
        .strip_prefix("clippy ")
        .and_then(crate::toolchain::parse_version)
        .is_some()
        && cargo == driver
        && rustc.starts_with("rustc ")
        && crate::toolchain::parse_version(rustc).is_some()
}

pub(super) fn unavailability(config: &LensConfig, rule: &str, document: &Value) -> Option<String> {
    let Some(check) = selected(document) else {
        return Some("selected profile check missing or ambiguous".into());
    };
    if let Some(reason) = eligibility(config, rule, check) {
        return Some(reason);
    }
    if !tested_backend_supported(check) {
        return Some("stable API negative coverage is not validated for the observed compiler/Clippy release; observed positives are retained".into());
    }
    let outcome = &check["evidence"];
    if check["status"] != "passed"
        || outcome["exit_code"] != 0
        || !outcome["reason"].is_null()
        || outcome["stdout_truncated"] != false
        || outcome["stderr_truncated"] != false
    {
        return Some("profile invocation failed/incomplete; observed positives are retained, but absence across lints/packages is not established".into());
    }
    None
}

fn tested_backend_supported(check: &Value) -> bool {
    let Ok(registry) = crate::lint_profiles::registry() else {
        return false;
    };
    let meta = &check["lint_profile"];
    let versions = &meta["backend"]["versions"];
    let clippy = versions["clippy_driver"]["stdout_tail"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    let rustc = versions["rustc"]["stdout_tail"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1);
    meta["tested_backend"] == registry.tested_backend
        && meta["tested_backend_version_match"] == true
        && Some(clippy.as_str()) == registry.tested_backend["clippy_version"].as_str()
        && rustc == registry.tested_backend["rustc_release"].as_str()
}

pub(crate) fn aliases(config: &LensConfig, document: &Value, diagnostic: &Value) -> Vec<Value> {
    let Some(check) = selected(document) else {
        return Vec::new();
    };
    let registry = super::contracts();
    registry["profile_rules"]
        .as_object()
        .into_iter()
        .flat_map(|rules| rules.iter())
        .filter(|(_, mapping)| mapping["diagnostic_code"] == diagnostic["code"])
        .filter(|(rule, _)| eligibility(config, rule, check).is_none())
        .filter_map(|(rule, mapping)| alias(config, document, check, diagnostic, rule, mapping))
        .collect()
}

fn alias(
    config: &LensConfig,
    document: &Value,
    check: &Value,
    diagnostic: &Value,
    rule: &str,
    mapping: &Value,
) -> Option<Value> {
    let observations = diagnostic["observations"]
        .as_array()?
        .iter()
        .filter(|observation| {
            observation["check_index"]
                .as_u64()
                .and_then(|index| document["data"]["checks"].get(index as usize))
                .is_some_and(|check| check["rule_id"] == "rust.official.clippy-profile")
        })
        .cloned()
        .collect::<Vec<_>>();
    if observations.is_empty() {
        return None;
    }
    let mut finding = diagnostic.clone();
    finding["rule_id"] = json!(rule);
    finding["id"] = json!(format!(
        "rqlens:api-profile:{}",
        crate::util::stable_hash(&format!("{rule}\0{}", diagnostic["id"]))
    ));
    finding["identity_version"] = json!("api-profile-diagnostic-v1");
    finding["category"] = json!("verified-gate");
    finding["counting_unit"] = mapping["counting_unit"].clone();
    finding["original_diagnostic_id"] = diagnostic["id"].clone();
    finding["original_rule_id"] = diagnostic["rule_id"].clone();
    finding["original_diagnostic"] = diagnostic.clone();
    finding["observations"] = json!(observations);
    finding["profile_evidence"] = json!({"selection": check["lint_profile"], "invocation": check["evidence"], "capability": check["api_rule_capabilities"]["rules"][rule]});
    if let Some(path) = diagnostic["path"].as_str() {
        finding["path"] = json!(crate::util::project_relative_path(
            &config.project_root,
            path
        ));
    }
    finding["package_name"] = package_name(config, diagnostic["package_id"].as_str());
    finding["scope"] = json!("recorded-compiled-profile-scope");
    Some(finding)
}
fn package_name(config: &LensConfig, id: Option<&str>) -> Value {
    config
        .cargo_metadata
        .iter()
        .chain(config.source_metadata.iter())
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .find(|package| package["id"].as_str() == id && id.is_some())
        .map_or(Value::Null, |package| package["name"].clone())
}

#[cfg(test)]
mod tests {
    use super::{tested_backend_supported, version_identities_supported};
    use serde_json::{Value, json};

    fn meta(clippy: &str, rustc: &str) -> anyhow::Result<Value> {
        let registry = crate::lint_profiles::registry()?;
        let probe = |stdout: &str| {
            json!({"status": "passed", "exit_code": 0, "reason": null,
            "stdout_truncated": false, "stderr_truncated": false, "stdout_tail": stdout})
        };
        Ok(json!({
            "tested_backend": registry.tested_backend,
            "tested_backend_version_match": true,
            "backend": {"inventory": probe(""), "versions": {
                "cargo_clippy": probe(clippy), "clippy_driver": probe(clippy), "rustc": probe(rustc)}},
        }))
    }

    #[test]
    fn only_the_tested_backend_supports_stable_negative_coverage() -> anyhow::Result<()> {
        let registry = crate::lint_profiles::registry()?;
        let clippy = format!(
            "{} (hash)",
            registry.tested_backend["clippy_version"]
                .as_str()
                .unwrap_or_default()
        );
        let rustc = format!(
            "rustc {} (hash)",
            registry.tested_backend["rustc_release"]
                .as_str()
                .unwrap_or_default()
        );
        let tested = meta(&clippy, &rustc)?;
        assert!(version_identities_supported(&tested));
        assert!(tested_backend_supported(&json!({"lint_profile": tested})));
        // An unknown identity and an untested release both abstain.
        let unknown = meta("clippy unknown", &rustc)?;
        assert!(!version_identities_supported(&unknown));
        assert!(!tested_backend_supported(&json!({"lint_profile": unknown})));
        let untested = meta("clippy 0.1.999 (hash)", "rustc 1.999.0 (hash)")?;
        assert!(version_identities_supported(&untested));
        assert!(!tested_backend_supported(
            &json!({"lint_profile": untested})
        ));
        Ok(())
    }
}
