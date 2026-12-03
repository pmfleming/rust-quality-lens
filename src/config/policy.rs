//! `[architecture]` boundary rules and `[policy]` rule limits and waivers.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchitectureConfig {
    #[serde(default)]
    pub(crate) rules: Vec<ArchitectureRule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchitectureRule {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) from: Vec<String>,
    #[serde(default)]
    pub(crate) allow: Vec<String>,
    #[serde(default)]
    pub(crate) deny: Vec<String>,
    #[serde(default)]
    pub(crate) level: PolicyRuleLevel,
}

impl ArchitectureConfig {
    pub(super) fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        for rule in &self.rules {
            if rule.id.trim().is_empty() || rule.from.is_empty() {
                bail!("architecture rules require a non-empty id and from patterns");
            }
            if rule.allow.is_empty() && rule.deny.is_empty() {
                bail!(
                    "architecture rule {} requires allow or deny patterns",
                    rule.id
                );
            }
            if !ids.insert(&rule.id) {
                bail!("duplicate architecture rule ID {}", rule.id);
            }
            if rule
                .from
                .iter()
                .chain(&rule.allow)
                .chain(&rule.deny)
                .any(|pattern| pattern.trim().is_empty())
            {
                bail!("architecture rule {} has an empty module pattern", rule.id);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicyConfig {
    #[serde(default)]
    pub(crate) rules: BTreeMap<String, PolicyRule>,
    #[serde(default)]
    pub(crate) waivers: Vec<PolicyWaiver>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PolicyRuleLevel {
    Off,
    Advisory,
    Warning,
    #[default]
    Error,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicyRule {
    #[serde(default)]
    pub(crate) level: PolicyRuleLevel,
    #[serde(default)]
    pub(crate) max: usize,
    #[serde(default)]
    pub(crate) exclude_paths: Vec<String>,
    #[serde(default)]
    pub(crate) exclude_packages: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicyWaiver {
    pub(crate) rule_id: String,
    #[serde(default)]
    pub(crate) path: Option<String>,
    pub(crate) reason: String,
    pub(crate) owner: String,
    pub(crate) expires: String,
}

impl PolicyConfig {
    pub(crate) fn external_adapters(&self) -> impl Iterator<Item = &str> {
        self.rules
            .iter()
            .filter(|(_, rule)| rule.level != PolicyRuleLevel::Off)
            .filter_map(|(id, _)| id.strip_prefix("external.")?.split('.').next())
    }

    pub(crate) fn active_waiver(&self, rule_id: &str, path: Option<&str>) -> Option<&PolicyWaiver> {
        self.waivers
            .iter()
            .find(|waiver| waiver.matches(rule_id, path) && !waiver.expired())
    }

    pub(crate) fn expired_waivers(&self) -> Vec<&PolicyWaiver> {
        self.waivers
            .iter()
            .filter(|waiver| waiver.expired())
            .collect()
    }

    pub(super) fn validate(&self) -> Result<()> {
        for (rule_id, rule) in &self.rules {
            if rule_id.trim().is_empty() {
                bail!("policy rule IDs must not be empty");
            }
            if rule
                .exclude_paths
                .iter()
                .chain(&rule.exclude_packages)
                .any(|value| value.trim().is_empty())
            {
                bail!("policy rule {rule_id} has an empty exclusion");
            }
        }
        for waiver in &self.waivers {
            if waiver.rule_id.trim().is_empty()
                || waiver.reason.trim().is_empty()
                || waiver.owner.trim().is_empty()
            {
                bail!("policy waivers require non-empty rule_id, reason, and owner");
            }
            crate::clock::parse_date(&waiver.expires).with_context(|| {
                format!(
                    "policy waiver {} has invalid expiry {}; expected YYYY-MM-DD",
                    waiver.rule_id, waiver.expires
                )
            })?;
        }
        Ok(())
    }
}

impl PolicyRule {
    pub(crate) fn includes(&self, path: Option<&str>, package: Option<&str>) -> bool {
        !self
            .exclude_paths
            .iter()
            .any(|pattern| path_pattern_matches(pattern, path))
            && !self
                .exclude_packages
                .iter()
                .any(|excluded| Some(excluded.as_str()) == package)
    }
}

impl PolicyRuleLevel {
    pub(crate) fn as_str(self) -> &'static str {
        const LEVEL_NAMES: [&str; 4] = ["off", "advisory", "warning", "error"];
        LEVEL_NAMES[self as usize]
    }
}

impl PolicyWaiver {
    fn matches(&self, rule_id: &str, path: Option<&str>) -> bool {
        self.rule_id == rule_id
            && self
                .path
                .as_deref()
                .is_none_or(|pattern| path_pattern_matches(pattern, path))
    }

    fn expired(&self) -> bool {
        crate::clock::parse_date(&self.expires)
            .map_or(true, |expiry| expiry < crate::clock::today())
    }
}

pub(super) fn path_pattern_matches(pattern: &str, path: Option<&str>) -> bool {
    let pattern = pattern.replace('\\', "/");
    let path = path.unwrap_or_default().replace('\\', "/");
    pattern
        .strip_suffix("/**")
        .map_or(path == pattern, |prefix| {
            let prefix = prefix.trim_end_matches('/');
            path == prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|remainder| remainder.starts_with('/'))
        })
}
