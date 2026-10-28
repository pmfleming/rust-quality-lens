use crate::util::{absolutize, bundled_helper_manifest, resolve_config_path, resolve_project_path};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const CONFIG_FILE_NAME: &str = "rqlens.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    project_name: Option<String>,
    project_root: Option<PathBuf>,
    source_roots: Option<Vec<String>>,
    fingerprint_inputs: Option<Vec<String>>,
    output_dir: Option<PathBuf>,
    rust: Option<RawRustConfig>,
    verification: Option<VerificationConfig>,
    architecture: Option<ArchitectureConfig>,
    history: Option<HistoryConfig>,
    profiles: Option<crate::profiles::ProfileConfig>,
    policy: Option<PolicyConfig>,
    testing_policy: Option<crate::testing_policy::Config>,
    design_review: Option<crate::design_review::Config>,
    balance_risk: Option<crate::balance_risk::Config>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRustConfig {
    helper_manifest: Option<PathBuf>,
    identity_resolution: Option<SemanticIdentityMode>,
    rust_analyzer: Option<PathBuf>,
    identity_timeout_seconds: Option<u64>,
    identity_offline: Option<bool>,
    identity_build_macros: Option<bool>,
    compiler_inventory_driver: Option<PathBuf>,
    compiler_inventory_target: Option<String>,
    architecture_backend: Option<ArchitectureBackend>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct VerificationConfig {
    pub(crate) lint_profile: Option<String>,
    pub(crate) timeout_seconds: u64,
    pub(crate) workspace: bool,
    pub(crate) all_targets: bool,
    pub(crate) include_ignored: bool,
    pub(crate) all_features: bool,
    pub(crate) locked: bool,
    pub(crate) no_default_features: bool,
    pub(crate) features: Vec<String>,
    pub(crate) exclude: Vec<String>,
    pub(crate) audit: bool,
    pub(crate) deny: bool,
    pub(crate) geiger: bool,
    pub(crate) unused_dependencies: bool,
    pub(crate) unused_dependency_backend: String,
    pub(crate) semver: bool,
    pub(crate) semver_baseline_rev: Option<String>,
    pub(crate) public_api: bool,
    pub(crate) public_api_backend: Option<String>,
    pub(crate) public_api_target: Option<String>,
    pub(crate) feature_matrix: bool,
    pub(crate) mutation: bool,
    pub(crate) flaky_test_runs: usize,
    pub(crate) fuzz_targets: Vec<String>,
    pub(crate) fuzz_seconds: u64,
    pub(crate) sanitizers: Vec<String>,
    pub(crate) miri: bool,
}

impl Default for VerificationConfig {
    fn default() -> Self {
        Self {
            lint_profile: None,
            timeout_seconds: 600,
            workspace: true,
            all_targets: true,
            include_ignored: false,
            all_features: false,
            locked: false,
            no_default_features: false,
            features: Vec::new(),
            exclude: Vec::new(),
            audit: false,
            deny: false,
            geiger: false,
            unused_dependencies: false,
            unused_dependency_backend: "cargo-shear".to_string(),
            semver: false,
            semver_baseline_rev: None,
            public_api: false,
            public_api_backend: None,
            public_api_target: None,
            feature_matrix: false,
            mutation: false,
            flaky_test_runs: 1,
            fuzz_targets: Vec::new(),
            fuzz_seconds: 30,
            sanitizers: Vec::new(),
            miri: false,
        }
    }
}

impl VerificationConfig {
    fn normalized(mut self) -> Self {
        self.timeout_seconds = self.timeout_seconds.max(1);
        self.flaky_test_runs = self.flaky_test_runs.max(1);
        self.fuzz_seconds = self.fuzz_seconds.max(1);
        self
    }

    pub(crate) fn cargo_arguments(
        &self,
        command: &str,
        include_targets: bool,
        doc_tests: bool,
    ) -> Vec<String> {
        let mut arguments = vec![command.to_string()];
        arguments.extend(self.cargo_scope_arguments(include_targets));
        if doc_tests {
            arguments.push("--doc".to_string());
        }
        if command == "doc" {
            arguments.push("--no-deps".to_string());
        }
        arguments
    }

    /// Executed Cargo tests, unlike discovery builds and doctests, use the
    /// configured libtest selection. Ignored fixtures require explicit opt-in.
    pub(crate) fn cargo_test_arguments(&self) -> Vec<String> {
        let mut arguments = self.cargo_arguments("test", true, false);
        self.append_test_harness_arguments(&mut arguments);
        arguments
    }

    pub(crate) fn test_harness_arguments(&self) -> Vec<String> {
        if self.include_ignored {
            vec!["--include-ignored".into()]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn append_test_harness_arguments(&self, arguments: &mut Vec<String>) {
        let harness = self.test_harness_arguments();
        if !harness.is_empty() {
            arguments.push("--".into());
            arguments.extend(harness);
        }
    }

    /// Cargo selection flags shared by verification and cargo-llvm-cov.
    pub(crate) fn cargo_scope_arguments(&self, include_targets: bool) -> Vec<String> {
        let mut arguments = Vec::new();
        if self.workspace {
            arguments.push("--workspace".to_string());
        }
        if include_targets && self.all_targets {
            arguments.push("--all-targets".to_string());
        }
        arguments.extend(self.cargo_feature_arguments());
        if self.locked {
            arguments.push("--locked".to_string());
        }
        if self.workspace {
            self.exclude.iter().for_each(|package| {
                arguments.extend(["--exclude".to_string(), package.clone()]);
            });
        }
        arguments
    }

    pub(crate) fn cargo_feature_arguments(&self) -> Vec<String> {
        if self.all_features {
            return vec!["--all-features".to_string()];
        }
        let mut arguments = Vec::new();
        if self.no_default_features {
            arguments.push("--no-default-features".to_string());
        }
        if !self.features.is_empty() {
            arguments.extend(["--features".to_string(), self.features.join(",")]);
        }
        arguments
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct HistoryConfig {
    pub(crate) window_days: u32,
    pub(crate) max_commit_files: usize,
    pub(crate) exclude_paths: Vec<String>,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            window_days: 90,
            max_commit_files: 50,
            exclude_paths: Vec::new(),
        }
    }
}

impl HistoryConfig {
    fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.window_days > 0 && self.window_days <= 36500,
            "history.window_days must be between 1 and 36500"
        );
        anyhow::ensure!(
            self.max_commit_files > 0,
            "history.max_commit_files must be positive"
        );
        for path in &self.exclude_paths {
            anyhow::ensure!(
                !path.is_empty()
                    && !Path::new(path).is_absolute()
                    && !path.split('/').any(|part| matches!(part, ".." | "."))
                    && !path.contains(['*', '?', '\\']),
                "history.exclude_paths must be project-relative file/directory prefixes, not globs"
            );
        }
        Ok(())
    }
}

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
    pub(crate) fn evaluate(
        &self,
        graph: &crate::facts::ModuleGraph,
    ) -> crate::architecture::ArchitectureEvaluation {
        crate::architecture::evaluate(self, graph)
    }

    fn validate(&self) -> Result<()> {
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

    fn validate(&self) -> Result<()> {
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
            chrono::NaiveDate::parse_from_str(&waiver.expires, "%Y-%m-%d").with_context(|| {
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
        chrono::NaiveDate::parse_from_str(&self.expires, "%Y-%m-%d")
            .map_or(true, |expiry| expiry < chrono::Utc::now().date_naive())
    }
}

fn path_pattern_matches(pattern: &str, path: Option<&str>) -> bool {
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

fn validate_unused_dependency_backend(backend: &str) -> Result<()> {
    if matches!(backend, "cargo-shear" | "cargo-udeps" | "cargo-machete") {
        Ok(())
    } else {
        bail!(
            "unsupported unused dependency backend {backend}; expected cargo-shear, cargo-udeps, or cargo-machete"
        )
    }
}

fn validate_sanitizers(sanitizers: &[String]) -> Result<()> {
    for sanitizer in sanitizers {
        if !matches!(sanitizer.as_str(), "address" | "leak" | "memory" | "thread") {
            bail!("unsupported sanitizer {sanitizer}; expected address, leak, memory, or thread");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SemanticIdentityMode {
    #[default]
    Auto,
    Required,
    Disabled,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ArchitectureBackend {
    #[default]
    Syntax,
    Compiler,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct LensConfig {
    pub(crate) project_name: String,
    pub(crate) project_root: PathBuf,
    pub(crate) source_roots: Vec<String>,
    pub(crate) fingerprint_inputs: Vec<String>,
    #[serde(skip)]
    pub(crate) cargo_metadata: Option<Value>,
    #[serde(skip)]
    pub(crate) source_metadata: Vec<Value>,
    #[serde(skip)]
    pub(crate) helper_metadata: Option<Value>,
    #[serde(skip)]
    pub(crate) output_dir: PathBuf,
    pub(crate) helper_manifest: PathBuf,
    pub(crate) identity_resolution: SemanticIdentityMode,
    pub(crate) rust_analyzer: PathBuf,
    pub(crate) identity_timeout_seconds: u64,
    pub(crate) identity_offline: bool,
    pub(crate) identity_build_macros: bool,
    pub(crate) compiler_inventory_driver: Option<PathBuf>,
    pub(crate) compiler_inventory_target: Option<String>,
    pub(crate) architecture_backend: ArchitectureBackend,
    pub(crate) verification: VerificationConfig,
    pub(crate) architecture: ArchitectureConfig,
    pub(crate) history: HistoryConfig,
    pub(crate) profiles: crate::profiles::ProfileConfig,
    pub(crate) policy: PolicyConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) testing_policy: Option<crate::testing_policy::Config>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) design_review: Option<crate::design_review::Config>,
    pub(crate) balance_risk: crate::balance_risk::Config,
}

impl LensConfig {
    pub(crate) fn compiler_architecture_for(&self, tool: &crate::tool::MeasureTool) -> bool {
        self.architecture_backend == ArchitectureBackend::Compiler
            && matches!(tool, crate::tool::MeasureTool::ArchitectureRules)
    }

    /// Parser-only fixtures: no Cargo metadata, helper discovery, or filesystem IO.
    #[cfg(test)]
    pub(crate) fn test_config(name: &str, root: &Path) -> Self {
        Self {
            project_name: name.to_string(),
            project_root: root.to_path_buf(),
            source_roots: vec![root.join("src").to_string_lossy().into_owned()],
            fingerprint_inputs: Vec::new(),
            cargo_metadata: None,
            source_metadata: Vec::new(),
            helper_metadata: None,
            output_dir: root.join("target/analysis"),
            helper_manifest: PathBuf::from("unused"),
            identity_resolution: SemanticIdentityMode::Disabled,
            rust_analyzer: PathBuf::from("rust-analyzer"),
            identity_timeout_seconds: 1,
            identity_offline: true,
            identity_build_macros: false,
            compiler_inventory_driver: None,
            compiler_inventory_target: None,
            architecture_backend: ArchitectureBackend::Syntax,
            verification: Default::default(),
            architecture: Default::default(),
            history: Default::default(),
            profiles: Default::default(),
            policy: Default::default(),
            testing_policy: None,
            design_review: None,
            balance_risk: Default::default(),
        }
    }

    pub(crate) fn input_fingerprint(&self) -> Value {
        crate::fingerprint::project(self)
    }

    pub(crate) fn source_fingerprint(&self) -> Value {
        // Path dependencies are mutable even when Cargo.lock is unchanged.
        // Fingerprint their inputs without adding them to the measured scope.
        let local_roots = local_package_roots(
            self.cargo_metadata
                .iter()
                .chain(self.source_metadata.iter())
                .chain(self.helper_metadata.iter()),
        );
        let mut roots = self.source_roots.clone();
        roots.extend(local_roots.iter().cloned());
        if let Some(parent) = self.helper_manifest.parent() {
            roots.push(parent.to_string_lossy().into_owned());
        }
        let mut extra_inputs = self.fingerprint_inputs.clone();
        if let Some(policy) = &self.testing_policy {
            extra_inputs.extend(
                std::iter::once(&policy.manifest)
                    .chain(&policy.evidence_inputs)
                    .chain(&policy.fault_evidence)
                    .map(|path| self.project_root.join(path).to_string_lossy().into_owned()),
            );
        }
        extra_inputs.push(self.helper_manifest.to_string_lossy().into_owned());
        extra_inputs.extend(local_workspace_inputs(&local_roots));
        let mut fingerprint = crate::util::quality_input_fingerprint(
            &self.project_root,
            &roots,
            &extra_inputs,
            &[self.output_dir.clone(), self.target_directory()],
        );
        if self.has_unresolved_path_dependencies() {
            fingerprint["complete"] = json!(false);
            if let Some(errors) = fingerprint["read_errors"].as_array_mut() {
                errors.push(json!(
                    "Cargo metadata did not resolve the complete project/helper path dependency graph"
                ));
            }
        }
        fingerprint
    }

    pub(crate) fn helper_fingerprint(&self) -> Value {
        let roots = local_package_roots(self.helper_metadata.iter());
        let mut inputs = local_workspace_inputs(&roots);
        inputs.insert(self.helper_manifest.to_string_lossy().into_owned());
        if let Some(driver) = &self.compiler_inventory_driver {
            inputs.insert(driver.to_string_lossy().into_owned());
        }
        crate::util::quality_input_fingerprint(
            self.helper_manifest.parent().unwrap_or(&self.project_root),
            &roots.into_iter().collect::<Vec<_>>(),
            &inputs.into_iter().collect::<Vec<_>>(),
            &[self.output_dir.clone(), self.target_directory()],
        )
    }

    fn has_unresolved_path_dependencies(&self) -> bool {
        self.helper_metadata.is_none()
            || self
                .cargo_metadata
                .iter()
                .chain(self.source_metadata.iter())
                .chain(self.helper_metadata.iter())
                .any(unresolved_paths)
    }

    pub(crate) fn target_directory(&self) -> PathBuf {
        self.cargo_metadata
            .as_ref()
            .and_then(|metadata| metadata["target_directory"].as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.project_root.join("target"))
    }

    pub(crate) fn load(path: Option<PathBuf>) -> Result<Self> {
        let (raw, config_dir) = read_config(path)?;
        Self::from_raw(raw, config_dir)
    }

    /// Calibration deliberately uses defaults, not a project's local policy.
    /// Share normal path/metadata preparation so its snapshot has the same guarantees.
    pub(crate) fn for_sources(
        name: &str,
        root: PathBuf,
        sources: Vec<PathBuf>,
        output: PathBuf,
        helper: &Path,
    ) -> Result<Self> {
        let raw = RawConfig {
            project_name: Some(name.into()),
            project_root: Some(root.clone()),
            source_roots: Some(
                sources
                    .into_iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
            ),
            output_dir: Some(absolutize(output)),
            rust: Some(RawRustConfig {
                helper_manifest: Some(helper.to_path_buf()),
                identity_timeout_seconds: Some(90),
                ..Default::default()
            }),
            ..Default::default()
        };
        Self::from_raw(raw, root)
    }

    fn from_raw(raw: RawConfig, config_dir: PathBuf) -> Result<Self> {
        let project_root =
            resolve_config_path(raw.project_root.unwrap_or_else(|| ".".into()), &config_dir);
        let project_root = fs::canonicalize(&project_root).unwrap_or(project_root);
        let rust = raw.rust.unwrap_or_default();
        let identity_offline = rust.identity_offline.unwrap_or(true);
        let verification = raw.verification.unwrap_or_default().normalized();
        crate::lint_profiles::validate_selection(verification.lint_profile.as_deref())?;
        anyhow::ensure!(
            verification
                .public_api_backend
                .as_deref()
                .is_none_or(|backend| matches!(backend, "cargo-public-api" | "rustdoc-json-v1")),
            "unsupported verification.public_api_backend"
        );
        // Resolve Cargo inputs once, before any measurement snapshot. Full
        // metadata may initialize Cargo.lock; the no-deps fallback stays useful
        // when optional dependencies are unavailable offline.
        let cargo_metadata = cargo_metadata(&project_root, identity_offline, false, &verification)
            .or_else(|| cargo_metadata(&project_root, identity_offline, true, &verification));
        let source_roots = raw.source_roots.map_or_else(
            || discover_rust_source_roots(&project_root, cargo_metadata.as_ref()),
            |roots| {
                roots
                    .into_iter()
                    .map(|path| {
                        resolve_project_path(PathBuf::from(path), &project_root)
                            .to_string_lossy()
                            .to_string()
                    })
                    .collect()
            },
        );
        let source_metadata = source_project_metadata(
            &source_roots,
            cargo_metadata.as_ref(),
            identity_offline,
            verification.locked,
        );
        let fingerprint_inputs = raw
            .fingerprint_inputs
            .unwrap_or_default()
            .into_iter()
            .map(|path| resolve_fingerprint_input(path, &project_root))
            .collect::<Result<Vec<_>>>()?;
        let output_dir = resolve_project_path(
            raw.output_dir.unwrap_or_else(|| "target/analysis".into()),
            &project_root,
        );
        let default_helper_manifest = bundled_helper_manifest()?;
        let helper_manifest = resolve_project_path(
            rust.helper_manifest.unwrap_or(default_helper_manifest),
            &project_root,
        );
        // Resolve helper dependencies (and initialize their lockfile) before any
        // measurement snapshot, just as for the measured project's Cargo graph.
        let helper_metadata = helper_metadata(&helper_manifest, identity_offline);
        let identity_resolution = rust.identity_resolution.unwrap_or_default();
        let rust_analyzer = rust
            .rust_analyzer
            .unwrap_or_else(|| PathBuf::from("rust-analyzer"));
        let identity_timeout_seconds = rust.identity_timeout_seconds.unwrap_or(60).max(1);
        validate_sanitizers(&verification.sanitizers)?;
        validate_unused_dependency_backend(&verification.unused_dependency_backend)?;
        let architecture = raw.architecture.unwrap_or_default();
        architecture.validate()?;
        let balance_risk = raw.balance_risk.unwrap_or_default();
        balance_risk.validate()?;
        let history = raw.history.unwrap_or_default();
        history.validate()?;
        let profiles = raw.profiles.unwrap_or_default();
        profiles.validate()?;
        let policy = raw.policy.unwrap_or_default();
        policy.validate()?;
        if let Some(testing) = &raw.testing_policy {
            testing.validate(&project_root, &fingerprint_inputs)?;
        }
        let project_name = raw.project_name.unwrap_or_else(|| {
            project_root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        Ok(Self {
            project_name,
            project_root,
            source_roots,
            fingerprint_inputs,
            cargo_metadata,
            source_metadata,
            helper_metadata,
            output_dir,
            helper_manifest,
            identity_resolution,
            rust_analyzer,
            identity_timeout_seconds,
            identity_offline,
            identity_build_macros: rust.identity_build_macros.unwrap_or(false),
            compiler_inventory_driver: rust
                .compiler_inventory_driver
                .map(|path| resolve_config_path(path, &config_dir)),
            compiler_inventory_target: rust.compiler_inventory_target,
            architecture_backend: rust.architecture_backend.unwrap_or_default(),
            verification,
            architecture,
            history,
            profiles,
            policy,
            testing_policy: raw.testing_policy,
            design_review: raw.design_review,
            balance_risk,
        })
    }
}

/// Nearest manifest is an ownership boundary, even if its Cargo metadata fails.
pub(crate) fn nearest_manifest(source: &Path) -> Option<PathBuf> {
    source
        .ancestors()
        .skip(1)
        .map(|parent| parent.join("Cargo.toml"))
        .find(|manifest| manifest.is_file())
}

fn source_project_metadata(
    roots: &[String],
    primary: Option<&Value>,
    offline: bool,
    locked: bool,
) -> Vec<Value> {
    let mut known = primary
        .into_iter()
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .filter_map(|package| package["manifest_path"].as_str())
        .map(PathBuf::from)
        .collect::<BTreeSet<_>>();
    let manifests = crate::util::iter_rust_files(roots)
        .iter()
        .filter_map(|path| nearest_manifest(path))
        .collect::<BTreeSet<_>>();
    // Independent projects do not inherit the primary workspace's feature names.
    let verification = VerificationConfig {
        locked,
        ..Default::default()
    };
    manifests
        .into_iter()
        .filter_map(|manifest| {
            if !known.insert(manifest.clone()) {
                return None;
            }
            let root = manifest.parent()?;
            let metadata = cargo_metadata(root, offline, false, &verification)
                .or_else(|| cargo_metadata(root, offline, true, &verification))?;
            known.extend(
                metadata["packages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|package| package["manifest_path"].as_str())
                    .map(PathBuf::from),
            );
            Some(metadata)
        })
        .collect()
}

fn local_package_roots<'a>(metadata: impl Iterator<Item = &'a Value>) -> BTreeSet<String> {
    metadata
        .flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten())
        .filter(|package| package["source"].is_null())
        .filter_map(|package| Path::new(package["manifest_path"].as_str()?).parent())
        .map(|root| root.to_string_lossy().into_owned())
        .collect()
}

pub(crate) fn helper_metadata(manifest: &Path, offline: bool) -> Option<Value> {
    let root = manifest.parent()?;
    cargo_metadata(root, offline, false, &VerificationConfig::default())
        .or_else(|| cargo_metadata(root, offline, true, &VerificationConfig::default()))
}

fn unresolved_paths(metadata: &Value) -> bool {
    metadata["resolve"].is_null()
        && metadata["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|package| package["dependencies"].as_array().into_iter().flatten())
            .any(|dependency| dependency["path"].is_string())
}

fn resolve_fingerprint_input(path: String, project_root: &Path) -> Result<String> {
    anyhow::ensure!(
        !path.trim().is_empty(),
        "fingerprint_inputs must not contain empty paths"
    );
    Ok(resolve_project_path(PathBuf::from(path), project_root)
        .to_string_lossy()
        .into_owned())
}

fn local_workspace_inputs(roots: &BTreeSet<String>) -> BTreeSet<String> {
    roots
        .iter()
        .filter_map(|root| {
            Path::new(root).ancestors().find(|directory| {
                fs::read_to_string(directory.join("Cargo.toml"))
                    .ok()
                    .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
                    .is_some_and(|value| value.get("workspace").is_some())
            })
        })
        .flat_map(|directory| {
            [
                "Cargo.toml",
                "Cargo.lock",
                "rust-toolchain",
                "rust-toolchain.toml",
                ".cargo/config",
                ".cargo/config.toml",
            ]
            .into_iter()
            .map(move |name| directory.join(name))
        })
        .filter(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

fn discover_rust_source_roots(project_root: &Path, metadata: Option<&Value>) -> Vec<String> {
    let roots = metadata
        .map(|metadata| metadata_source_roots(project_root, metadata))
        .unwrap_or_default();
    if roots.is_empty() {
        vec![project_root.join("src").to_string_lossy().to_string()]
    } else {
        roots
            .into_iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect()
    }
}

pub(crate) fn cargo_metadata(
    project_root: &Path,
    offline: bool,
    no_dependencies: bool,
    verification: &VerificationConfig,
) -> Option<Value> {
    let mut command = Command::new("cargo");
    command
        .args(["metadata", "--format-version", "1"])
        .current_dir(project_root);
    if offline {
        command.arg("--offline");
    }
    if no_dependencies {
        command.arg("--no-deps");
    }
    if verification.locked {
        command.arg("--locked");
    }
    command.args(verification.cargo_feature_arguments());
    crate::command_runner::checked_output(&mut command, std::time::Duration::from_secs(30))
        .ok()
        .and_then(|output| serde_json::from_str(&output.stdout).ok())
}

fn metadata_source_roots(project_root: &Path, metadata: &Value) -> BTreeSet<PathBuf> {
    let project_root = absolutize(project_root);
    metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|package| {
            let manifest = PathBuf::from(package["manifest_path"].as_str()?);
            let package_root = manifest.parent()?.to_path_buf();
            absolutize(&package_root)
                .starts_with(&project_root)
                .then_some((package, package_root))
        })
        .flat_map(|(package, package_root)| {
            let conventional = package_root.join("src");
            let mut roots = BTreeSet::new();
            if conventional.is_dir() {
                roots.insert(conventional);
            }
            for target in package["targets"].as_array().into_iter().flatten() {
                let Some(source) = target["src_path"].as_str().map(PathBuf::from) else {
                    continue;
                };
                if !source.starts_with(package_root.join("src"))
                    && let Some(parent) = source.parent()
                {
                    // A target root such as tools/cli.rs can declare modules below
                    // tools/cli/. Scan from its containing directory so those files
                    // are measured and their module keys remain target-relative.
                    roots.insert(parent.to_path_buf());
                }
            }
            roots
        })
        .collect()
}

pub(crate) fn discover_config(start: impl AsRef<Path>) -> Option<PathBuf> {
    let mut dir = absolutize(start);
    if dir.is_file() {
        dir.pop();
    }
    loop {
        let candidate = dir.join(CONFIG_FILE_NAME);
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Review-only inspection must not run Cargo, build scripts or helper discovery.
pub(crate) fn design_review_configuration(
    path: Option<PathBuf>,
) -> Result<(PathBuf, Option<crate::design_review::Config>)> {
    let (raw, directory) = read_config(path)?;
    let root = resolve_project_path(
        raw.project_root.unwrap_or_else(|| PathBuf::from(".")),
        &directory,
    );
    Ok((fs::canonicalize(&root).unwrap_or(root), raw.design_review))
}

fn read_config(path: Option<PathBuf>) -> Result<(RawConfig, PathBuf)> {
    let path = resolve_config_input(path)?;
    let directory = path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let raw = match path {
        Some(path) => toml::from_str(
            &fs::read_to_string(&path)
                .with_context(|| format!("reading config {}", path.display()))?,
        )?,
        None => RawConfig::default(),
    };
    Ok((raw, directory))
}

fn resolve_config_input(path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(path) = path {
        let path = absolutize(path);
        if !path.exists() {
            bail!("config file does not exist: {}", path.display());
        }
        return Ok(Some(path));
    }
    Ok(discover_config(std::env::current_dir()?).map(absolutize))
}

pub(crate) fn write_default_config(path: Option<PathBuf>, force: bool) -> Result<PathBuf> {
    let target = absolutize(path.unwrap_or_else(|| CONFIG_FILE_NAME.into()));
    if target.exists() && !force {
        bail!(
            "config already exists at {}; pass --force to overwrite it",
            target.display()
        );
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let project_root = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let project_name = project_root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    fs::write(
        &target,
        format!(
            r#"project_name = "{project_name}"
project_root = "."
# source_roots is optional; Cargo workspace and local path packages are discovered automatically.
# Include non-Rust build/test inputs (files or directories); missing paths make evidence partial.
fingerprint_inputs = []
output_dir = "target/analysis"

[rust]
identity_resolution = "auto"
rust_analyzer = "rust-analyzer"
identity_timeout_seconds = 60
identity_offline = true
# Trusted projects only: execute build scripts and procedural macros for identity.
identity_build_macros = false
# Opt-in compiler-backed type inventory; runs Cargo/build scripts/procedural macros.
# compiler_inventory_driver = "/path/to/rqlens-compiler-inventory"
# compiler_inventory_target = "x86_64-unknown-linux-gnu"
# Opt-in compiler graph for architecture-rules only (requires the adapter above).
architecture_backend = "syntax" # syntax or compiler

[verification]
timeout_seconds = 600
workspace = true
all_targets = true
all_features = false
# Enable in CI when Cargo.lock is committed.
locked = false
audit = false
deny = false
geiger = false
unused_dependencies = false
unused_dependency_backend = "cargo-shear"
semver = false
# Optional compiler-derived reachable API inventory (cargo-public-api):
public_api = false
# Optional rustdoc 1.95 / JSON 57 enrichment; unstable support must be supplied by caller.
# public_api_backend = "rustdoc-json-v1"
# public_api_target = "x86_64-unknown-linux-gnu"
feature_matrix = false
# Optional behavioral evidence (requires cargo-mutants):
mutation = false
# Set above 1 in CI to detect order-dependent or intermittent failures.
flaky_test_runs = 1
# Behavioral safety checks are opt-in and usually run on nightly:
fuzz_targets = []
fuzz_seconds = 30
sanitizers = [] # address, leak, memory, or thread
miri = false

# Optional behavior ownership and test-value review (does not execute tests):
# [testing_policy]
# manifest = "rqlens-testing.toml"
# evidence_inputs = ["docs/testing-requirements.md"]

# Optional Cargo-qualified architecture constraints:
# [[architecture.rules]]
# id = "domain-does-not-use-infrastructure"
# from = ["app::lib::domain::**"]
# deny = ["app::lib::infrastructure::**"]
# level = "error"

# Optional executed profiles (run separately with `rqlens profiles`):
# [[profiles.compatibility]]
# id = "minimum-default"
# toolchain = "msrv"
# operation = "check"
# [[profiles.resources]]
# id = "release-build"
# kind = "build"
# release = true

# Stable rule limits prevent new findings while allowing an explicit baseline:
# [policy.rules."rust.reliability.expect"]
# level = "error"
# max = 0
# exclude_paths = ["src/generated/**"]
# exclude_packages = ["generated-bindings"]

# Temporary exceptions must be owned, justified, and time-bounded:
# [[policy.waivers]]
# rule_id = "rust.project.license"
# reason = "Owner license decision is pending"
# owner = "project-maintainers"
# expires = "2026-12-31"
"#
        ),
    )?;
    Ok(target)
}

pub(crate) fn config_schema() -> Result<Value> {
    Ok(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://example.local/rqlens.schema.json",
        "title": "rust-quality-lens config",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "project_name": {"type": "string"},
            "project_root": {"type": "string", "default": "."},
            "source_roots": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Optional explicit roots. When omitted, local Cargo package roots are discovered automatically."
            },
            "fingerprint_inputs": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": [], "description": "Additional project-relative files or directories hashed by content, including non-Rust build/test assets. Missing inputs make evidence partial."},
            "output_dir": {"type": "string", "default": "target/analysis"},
            "rust": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "helper_manifest": {"type": "string"},
                    "identity_resolution": {"type": "string", "enum": ["auto", "required", "disabled"], "default": "auto"},
                    "rust_analyzer": {"type": "string", "default": "rust-analyzer"},
                    "identity_timeout_seconds": {"type": "integer", "minimum": 1, "default": 60},
                    "identity_offline": {"type": "boolean", "default": true},
                    "compiler_inventory_driver": {"type": "string", "description": "Opt-in pinned rustc HIR adapter; executes trusted project builds, macros and build scripts. Relative to the configuration file."},
                    "compiler_inventory_target": {"type": "string", "description": "Compiler inventory target triple; defaults to the adapter compiler host."},
                    "architecture_backend": {"type": "string", "enum": ["syntax", "compiler"], "default": "syntax", "description": "Compiler opts architecture-rules into the trusted pinned compiler adapter. Other source/body measurements and scoring remain syntax-based."},
                    "identity_build_macros": {"type": "boolean", "default": false,
                        "description": "Trusted projects only: allow rust-analyzer to execute build scripts and procedural macros"}
                }
            },
            "verification": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "lint_profile": crate::lint_profiles::selection_schema()?,
                    "timeout_seconds": {"type": "integer", "minimum": 1, "default": 600},
                    "workspace": {"type": "boolean", "default": true},
                    "all_targets": {"type": "boolean", "default": true},
                    "include_ignored": {"type": "boolean", "default": false, "description": "Opt in to ignored libtest fixtures for executed tests, correctness, coverage and repeated runs (not doctests or test discovery). Required fixture dependencies must be available."},
                    "all_features": {"type": "boolean", "default": false},
                    "locked": {"type": "boolean", "default": false, "description": "Pass --locked to Cargo verification and coverage commands."},
                    "no_default_features": {"type": "boolean", "default": false},
                    "features": {"type": "array", "items": {"type": "string"}, "default": []},
                    "exclude": {"type": "array", "items": {"type": "string"}, "default": []},
                    "audit": {"type": "boolean", "default": false},
                    "deny": {"type": "boolean", "default": false},
                    "geiger": {"type": "boolean", "default": false},
                    "unused_dependencies": {"type": "boolean", "default": false},
                    "unused_dependency_backend": {"type": "string", "enum": ["cargo-shear", "cargo-udeps", "cargo-machete"], "default": "cargo-shear"},
                    "semver": {"type": "boolean", "default": false},
                    "semver_baseline_rev": {"type": "string"},
                    "public_api": {"type": "boolean", "default": false},
                    "public_api_backend": {"type": "string", "enum": ["cargo-public-api", "rustdoc-json-v1"]},
                    "public_api_target": {"type": "string"},
                    "feature_matrix": {"type": "boolean", "default": false},
                    "mutation": {"type": "boolean", "default": false},
                    "flaky_test_runs": {"type": "integer", "minimum": 1, "default": 1},
                    "fuzz_targets": {"type": "array", "items": {"type": "string"}, "default": []},
                    "fuzz_seconds": {"type": "integer", "minimum": 1, "default": 30},
                    "sanitizers": {"type": "array", "items": {"type": "string", "enum": ["address", "leak", "memory", "thread"]}, "default": []},
                    "miri": {"type": "boolean", "default": false}
                }
            },
            "testing_policy": crate::testing_policy::config_schema(),
            "design_review": crate::design_review::config_schema(),
            "balance_risk": crate::balance_risk::config_schema(),
            "profiles": crate::profiles::config::schema(),
            "history": {
                "type": "object", "additionalProperties": false,
                "properties": {
                    "window_days": {"type": "integer", "minimum": 1, "maximum": 36500, "default": 90},
                    "max_commit_files": {"type": "integer", "minimum": 1, "default": 50},
                    "exclude_paths": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": [], "description": "Project-relative file/directory prefixes; no globs. Excluded from maintenance history."}
                }
            },
            "architecture": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rules": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["id", "from"],
                            "properties": {
                                "id": {"type": "string", "minLength": 1},
                                "from": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                                "allow": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": []},
                                "deny": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": []},
                                "level": {"type": "string", "enum": ["off", "advisory", "warning", "error"], "default": "error"}
                            },
                            "anyOf": [{"required": ["allow"]}, {"required": ["deny"]}]
                        },
                        "default": []
                    }
                }
            },
            "policy": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rules": {
                        "type": "object",
                        "additionalProperties": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "level": {"type": "string", "enum": ["off", "advisory", "warning", "error"], "default": "error"},
                                "max": {"type": "integer", "minimum": 0, "default": 0},
                                "exclude_paths": {"type": "array", "items": {"type": "string"}, "default": []},
                                "exclude_packages": {"type": "array", "items": {"type": "string"}, "default": []}
                            }
                        },
                        "default": {}
                    },
                    "waivers": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["rule_id", "reason", "owner", "expires"],
                            "properties": {
                                "rule_id": {"type": "string"},
                                "path": {"type": "string"},
                                "reason": {"type": "string"},
                                "owner": {"type": "string"},
                                "expires": {"type": "string", "format": "date"}
                            }
                        },
                        "default": []
                    }
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        LensConfig, PolicyConfig, PolicyRule, PolicyRuleLevel, PolicyWaiver, RawConfig,
        VerificationConfig, metadata_source_roots,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn verification_defaults_and_explicit_overrides_share_one_definition() -> anyhow::Result<()> {
        let empty: VerificationConfig = toml::from_str("")?;
        assert_eq!(
            serde_json::to_value(empty.normalized())?,
            serde_json::to_value(VerificationConfig::default())?
        );
        let supplied: VerificationConfig = toml::from_str(
            "timeout_seconds = 0\nworkspace = false\nall_targets = false\nlocked = true\nflaky_test_runs = 0\nfuzz_seconds = 0\nfeatures = ['dbus']\n",
        )?;
        let expected = VerificationConfig {
            timeout_seconds: 1,
            workspace: false,
            all_targets: false,
            locked: true,
            flaky_test_runs: 1,
            fuzz_seconds: 1,
            features: vec!["dbus".into()],
            ..VerificationConfig::default()
        };
        assert_eq!(
            serde_json::to_value(supplied.normalized())?,
            serde_json::to_value(expected)?
        );
        cargo_arguments_preserve_reproducible_workspace_scope();
        Ok(())
    }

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

    #[test]
    fn project_root_is_canonicalized_for_stable_path_identity() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let config_dir = root.path().join("config");
        std::fs::create_dir_all(project.join("src"))?;
        std::fs::create_dir_all(&config_dir)?;
        std::fs::write(project.join("src/lib.rs"), "")?;
        std::fs::write(
            config_dir.join("rqlens.toml"),
            "project_root = \"../project/../project\"\n",
        )?;
        let config = LensConfig::load(Some(config_dir.join("rqlens.toml")))?;
        assert_eq!(config.project_root, std::fs::canonicalize(project)?);
        cargo_metadata_discovers_local_package_source_roots(&config.project_root)
    }

    #[test]
    fn ignored_test_selection_is_explicit_and_does_not_change_discovery_or_doctests() {
        let default = VerificationConfig::default();
        assert_eq!(
            default.cargo_test_arguments(),
            default.cargo_arguments("test", true, false)
        );
        let opted_in = VerificationConfig {
            include_ignored: true,
            ..default.clone()
        };
        assert_eq!(opted_in.test_harness_arguments(), ["--include-ignored"]);
        let mut expected = default.cargo_test_arguments();
        expected.extend(["--".into(), "--include-ignored".into()]);
        assert_eq!(opted_in.cargo_test_arguments(), expected);
        for (command, targets, docs) in [
            ("test", true, false),
            ("test", false, true),
            ("check", true, false),
        ] {
            assert_eq!(
                opted_in.cargo_arguments(command, targets, docs),
                default.cargo_arguments(command, targets, docs)
            );
        }
    }

    fn cargo_arguments_preserve_reproducible_workspace_scope() {
        let verification = VerificationConfig {
            locked: true,
            features: vec!["serde".to_string(), "cli".to_string()],
            exclude: vec!["generated".to_string()],
            ..VerificationConfig::default()
        };
        assert_eq!(
            verification.cargo_arguments("test", true, false),
            [
                "test",
                "--workspace",
                "--all-targets",
                "--features",
                "serde,cli",
                "--locked",
                "--exclude",
                "generated",
            ]
        );
    }

    fn cargo_metadata_discovers_local_package_source_roots(
        application: &std::path::Path,
    ) -> anyhow::Result<()> {
        let helper = application.join("crates/helper");
        std::fs::create_dir_all(application.join("src"))?;
        std::fs::create_dir_all(helper.join("src"))?;
        let metadata = json!({
            "packages": [
                {
                    "manifest_path": application.join("Cargo.toml"),
                    "targets": [
                        {"src_path": application.join("src/lib.rs")},
                        {"src_path": application.join("tools/custom.rs")}
                    ]
                },
                {
                    "manifest_path": helper.join("Cargo.toml"),
                    "targets": [{"src_path": helper.join("src/lib.rs")}]
                },
                {
                    "manifest_path": "/outside/registry/dependency/Cargo.toml",
                    "targets": [{"src_path": "/outside/registry/dependency/src/lib.rs"}]
                }
            ]
        });
        let roots = metadata_source_roots(application, &metadata);
        assert!(roots.contains(&application.join("src")));
        assert!(roots.contains(&application.join("tools")));
        assert!(roots.contains(&helper.join("src")));
        assert_eq!(roots.len(), 3);
        Ok(())
    }
}
