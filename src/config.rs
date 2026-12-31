use crate::util::{absolutize, bundled_helper_manifest, resolve_config_path, resolve_project_path};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

mod cargo;
mod history;
mod policy;
pub(crate) mod profiles;
mod schema;
mod verification;
pub(crate) use cargo::{cargo_metadata, helper_metadata, nearest_manifest};
use cargo::{
    discover_rust_source_roots, local_package_roots, local_workspace_inputs,
    prepare_path_package_lockfiles, resolve_fingerprint_input, source_project_metadata,
    unresolved_paths,
};
pub(crate) use history::HistoryConfig;
pub(crate) use policy::{
    ArchitectureConfig, ArchitectureRule, PolicyConfig, PolicyRuleLevel, PolicyWaiver,
};
use profiles::ProfileConfig;
pub(crate) use schema::config_schema;
pub(crate) use verification::VerificationConfig;

pub(crate) const CONFIG_FILE_NAME: &str = "rqlens.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    project_name: Option<String>,
    project_root: Option<PathBuf>,
    source_roots: Option<Vec<String>>,
    fingerprint_inputs: Vec<String>,
    output_dir: Option<PathBuf>,
    rust: RawRustConfig,
    verification: Option<VerificationConfig>,
    architecture: ArchitectureConfig,
    history: HistoryConfig,
    profiles: ProfileConfig,
    policy: PolicyConfig,
    testing_policy: Option<crate::testing_policy::Config>,
    design_review: Option<crate::design_review::Config>,
    balance_risk: crate::balance_risk::Config,
    adoption: crate::adoption::Config,
    runs: RunsConfig,
    limits: crate::limits::Config,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawRustConfig {
    helper_manifest: Option<PathBuf>,
    identity_resolution: SemanticIdentityMode,
    rust_analyzer: Option<PathBuf>,
    identity_timeout_seconds: Option<u64>,
    identity_offline: Option<bool>,
    identity_build_macros: BuildMacros,
    type_inventory: TypeInventory,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SemanticIdentityMode {
    #[default]
    Auto,
    Required,
    Disabled,
}

/// Source of the type-health inventory.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TypeInventory {
    /// Authored syntax; macro-generated types and impls stay unknown.
    #[default]
    Syntax,
    /// rustdoc JSON with private items: types and impls after macro
    /// expansion and derives, for library targets. Needs unstable rustdoc
    /// support from the caller (a nightly toolchain or RUSTC_BOOTSTRAP=1).
    Rustdoc,
}

/// When identity resolution builds the project's build scripts and
/// procedural macros, which runs their code.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum BuildMacros {
    /// `false`: never.
    #[default]
    Never,
    /// `true`: in every pass.
    Always,
    /// `"heavy"`: in heavy passes only, `rqlens enforce` and
    /// `rqlens measure --heavy`.
    Heavy,
}

/// The spelling of [`BuildMacros::Heavy`].
const HEAVY: &str = "heavy";

impl BuildMacros {
    /// Whether a pass, heavy or light, builds them.
    pub(crate) fn in_pass(self, heavy: bool) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Heavy => heavy,
        }
    }
}

impl Serialize for BuildMacros {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Never => serializer.serialize_bool(false),
            Self::Always => serializer.serialize_bool(true),
            Self::Heavy => serializer.serialize_str(HEAVY),
        }
    }
}

impl<'de> Deserialize<'de> for BuildMacros {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Flag(bool),
            Name(String),
        }
        match Written::deserialize(deserializer)? {
            Written::Flag(false) => Ok(Self::Never),
            Written::Flag(true) => Ok(Self::Always),
            Written::Name(name) if name == HEAVY => Ok(Self::Heavy),
            Written::Name(name) => Err(serde::de::Error::custom(format!(
                "identity_build_macros is false, true or \"{HEAVY}\", not \"{name}\""
            ))),
        }
    }
}

/// `[runs]`: whether this project's runs are recorded, and under which panel.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RunsConfig {
    pub(crate) record: bool,
    /// Names the part of the project this configuration measures. Run
    /// history follows each panel's findings on their own, so a run of one
    /// part does not resolve what another part reported.
    pub(crate) panel: Option<String>,
}

impl RunsConfig {
    fn validate(&self) -> Result<()> {
        let blank = |panel: &String| panel.trim().is_empty() || panel.trim() != panel;
        anyhow::ensure!(
            !self.panel.as_ref().is_some_and(blank),
            "runs.panel must not be blank or start or end with whitespace"
        );
        Ok(())
    }
}

impl Default for RunsConfig {
    fn default() -> Self {
        Self {
            record: true,
            panel: None,
        }
    }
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
    /// When identity resolution builds build scripts and procedural macros.
    pub(crate) identity_build_macros: BuildMacros,
    /// Whether this command is a heavy pass ([`Self::heavy`]). Both passes
    /// measure the same inputs, so it is not part of the input fingerprint;
    /// evidence records whether macros were built
    /// (`semantic_identity.macros_built`), and its reuse basis includes the
    /// analyzer settings that follow from it.
    #[serde(skip)]
    pub(crate) heavy_pass: bool,
    pub(crate) type_inventory: TypeInventory,
    pub(crate) verification: VerificationConfig,
    pub(crate) architecture: ArchitectureConfig,
    pub(crate) history: HistoryConfig,
    pub(crate) profiles: ProfileConfig,
    pub(crate) policy: PolicyConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) testing_policy: Option<crate::testing_policy::Config>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) design_review: Option<crate::design_review::Config>,
    pub(crate) balance_risk: crate::balance_risk::Config,
    pub(crate) adoption: crate::adoption::Config,
    /// Run history is not evidence, so it is not part of the config digest.
    #[serde(skip)]
    pub(crate) runs: RunsConfig,
    /// Limits judge evidence; they do not change what a measurement produces.
    #[serde(skip)]
    pub(crate) limits: crate::limits::Config,
    /// The config file read, if any; limits compare with its previous commit.
    #[serde(skip)]
    pub(crate) config_file: Option<PathBuf>,
}

impl LensConfig {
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
            identity_build_macros: BuildMacros::Never,
            heavy_pass: false,
            type_inventory: TypeInventory::Syntax,
            verification: Default::default(),
            architecture: Default::default(),
            history: Default::default(),
            profiles: Default::default(),
            policy: Default::default(),
            testing_policy: None,
            design_review: None,
            balance_risk: Default::default(),
            adoption: Default::default(),
            runs: Default::default(),
            limits: Default::default(),
            config_file: None,
        }
    }

    /// This configuration for a heavy pass, which builds build scripts and
    /// procedural macros when `identity_build_macros` is `"heavy"`.
    pub(crate) fn heavy(mut self) -> Self {
        self.heavy_pass = true;
        self
    }

    /// Whether identity resolution in this pass builds the project's build
    /// scripts and procedural macros.
    pub(crate) fn builds_macros(&self) -> bool {
        self.identity_build_macros.in_pass(self.heavy_pass)
    }

    /// The current input fingerprint, computed again for `caller`; run
    /// history records each such computation as a `fingerprint-recheck`.
    pub(crate) fn input_fingerprint(&self, caller: &'static str) -> Value {
        let mut computing = crate::runs::phase("fingerprint-recheck");
        computing.detail(caller);
        crate::fingerprint::project(self)
    }

    pub(crate) fn source_fingerprint(&self) -> Value {
        self.source_inputs(None)
    }

    /// [`Self::source_fingerprint`], recording each file's digest in `files`.
    pub(crate) fn source_inputs(
        &self,
        files: Option<&mut crate::fingerprint::InputFiles>,
    ) -> Value {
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
        let mut fingerprint = crate::fingerprint::quality_input_fingerprint(
            &self.project_root,
            &roots,
            &extra_inputs,
            &[self.output_dir.clone(), self.target_directory()],
            files,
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

    pub(crate) fn helper_fingerprint(
        &self,
        files: Option<&mut crate::fingerprint::InputFiles>,
    ) -> Value {
        let roots = local_package_roots(self.helper_metadata.iter());
        let mut inputs = local_workspace_inputs(&roots);
        inputs.insert(self.helper_manifest.to_string_lossy().into_owned());
        crate::fingerprint::quality_input_fingerprint(
            self.helper_manifest.parent().unwrap_or(&self.project_root),
            &roots.into_iter().collect::<Vec<_>>(),
            &inputs.into_iter().collect::<Vec<_>>(),
            &[self.output_dir.clone(), self.target_directory()],
            files,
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

    /// The configuration's Cargo metadata when it is what `cargo metadata
    /// --format-version 1` prints with `features`, offline if `offline`, and
    /// dependencies resolved: loading asked for the same with `--locked`
    /// when configured, which only adds a way to fail, so a success resolves
    /// the same graph. How long either call may wait does not matter: a
    /// bound only stops a command that never answers. Only manifests that
    /// change after loading, which the input fingerprint covers, could tell
    /// them apart.
    pub(crate) fn metadata_as_if_run(&self, offline: bool, features: &[&str]) -> Option<&Value> {
        let same = self.identity_offline == offline
            && self.verification.cargo_feature_arguments() == features;
        let metadata = self.cargo_metadata.as_ref()?;
        (same && !metadata["resolve"].is_null()).then_some(metadata)
    }

    /// The workspace members of the configuration's Cargo metadata, in the
    /// order `cargo metadata --no-deps` lists them, which neither features
    /// nor `--locked` change. `None` when loading could not read metadata.
    pub(crate) fn workspace_packages(&self) -> Option<Vec<&Value>> {
        let metadata = self.cargo_metadata.as_ref()?;
        let packages = metadata["packages"].as_array()?;
        let members = metadata["workspace_members"].as_array()?;
        let member = |id: &Value| packages.iter().find(|package| package["id"] == *id);
        members.iter().map(member).collect()
    }

    pub(crate) fn target_directory(&self) -> PathBuf {
        self.cargo_metadata
            .as_ref()
            .and_then(|metadata| metadata["target_directory"].as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.project_root.join("target"))
    }

    pub(crate) fn load(path: Option<PathBuf>) -> Result<Self> {
        // Loading resolves Cargo metadata, which can take seconds.
        let _loading = crate::runs::phase("config");
        let (raw, config_dir, config_file) = read_config(path)?;
        Self::from_raw(raw, config_dir, config_file)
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
            rust: RawRustConfig {
                helper_manifest: Some(helper.to_path_buf()),
                identity_timeout_seconds: Some(90),
                ..Default::default()
            },
            ..Default::default()
        };
        Self::from_raw(raw, root, None)
    }

    fn from_raw(raw: RawConfig, config_dir: PathBuf, config_file: Option<PathBuf>) -> Result<Self> {
        let project_root =
            resolve_config_path(raw.project_root.unwrap_or_else(|| ".".into()), &config_dir);
        let project_root = fs::canonicalize(&project_root).unwrap_or(project_root);
        let rust = raw.rust;
        let identity_offline = rust.identity_offline.unwrap_or(true);
        let verification = raw.verification.unwrap_or_default().normalized();
        verification.validate()?;
        // Resolve Cargo inputs once, before any measurement snapshot. Full
        // metadata may initialize Cargo.lock; the no-deps fallback stays useful
        // when optional dependencies are unavailable offline.
        let cargo_metadata = cargo_metadata(&project_root, identity_offline, false, &verification)
            .or_else(|| cargo_metadata(&project_root, identity_offline, true, &verification));
        let source_roots = source_roots(raw.source_roots, &project_root, cargo_metadata.as_ref());
        let source_metadata = source_project_metadata(
            &source_roots,
            cargo_metadata.as_ref(),
            identity_offline,
            verification.locked,
        );
        prepare_path_package_lockfiles(
            &project_root,
            cargo_metadata.iter().chain(&source_metadata),
            identity_offline,
        );
        let fingerprint_inputs = raw
            .fingerprint_inputs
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
        let config = Self {
            project_name: raw
                .project_name
                .unwrap_or_else(|| directory_name(&project_root)),
            project_root,
            source_roots,
            fingerprint_inputs,
            cargo_metadata,
            source_metadata,
            helper_metadata,
            output_dir,
            helper_manifest,
            identity_resolution: rust.identity_resolution,
            rust_analyzer: rust.rust_analyzer.unwrap_or_else(|| "rust-analyzer".into()),
            identity_timeout_seconds: rust.identity_timeout_seconds.unwrap_or(60).max(1),
            identity_offline,
            identity_build_macros: rust.identity_build_macros,
            heavy_pass: false,
            type_inventory: rust.type_inventory,
            verification,
            architecture: raw.architecture,
            history: raw.history,
            profiles: raw.profiles,
            policy: raw.policy,
            testing_policy: raw.testing_policy,
            design_review: raw.design_review,
            balance_risk: raw.balance_risk,
            adoption: raw.adoption,
            runs: raw.runs,
            limits: raw.limits,
            config_file,
        };
        config.validate_sections()?;
        crate::runs::project_loaded(&config);
        Ok(config)
    }

    /// Checks each section's own rules.
    fn validate_sections(&self) -> Result<()> {
        self.architecture.validate()?;
        self.balance_risk.validate()?;
        self.adoption.validate()?;
        self.history.validate()?;
        self.profiles.validate()?;
        self.policy.validate()?;
        self.limits.validate()?;
        self.runs.validate()?;
        match &self.testing_policy {
            Some(testing) => testing.validate(&self.project_root, &self.fingerprint_inputs),
            None => Ok(()),
        }
    }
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

/// Configured source roots resolved against the project root, else discovered ones.
fn source_roots(
    configured: Option<Vec<String>>,
    project_root: &Path,
    cargo_metadata: Option<&Value>,
) -> Vec<String> {
    let Some(roots) = configured else {
        return discover_rust_source_roots(project_root, cargo_metadata);
    };
    roots
        .into_iter()
        .map(|path| {
            resolve_project_path(PathBuf::from(path), project_root)
                .to_string_lossy()
                .to_string()
        })
        .collect()
}

/// The last component of `path`, for a project without a configured name.
fn directory_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}

/// Review-only inspection must not run Cargo, build scripts or helper discovery.
pub(crate) fn design_review_configuration(
    path: Option<PathBuf>,
) -> Result<(PathBuf, Option<crate::design_review::Config>)> {
    let (raw, directory, _) = read_config(path)?;
    let root = resolve_project_path(
        raw.project_root.unwrap_or_else(|| PathBuf::from(".")),
        &directory,
    );
    Ok((fs::canonicalize(&root).unwrap_or(root), raw.design_review))
}

/// The raw config, the directory relative paths resolve against, and the
/// file read, if any.
fn read_config(path: Option<PathBuf>) -> Result<(RawConfig, PathBuf, Option<PathBuf>)> {
    let path = resolve_config_input(path)?;
    let directory = path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let raw = match &path {
        Some(path) => toml::from_str(
            &fs::read_to_string(path)
                .with_context(|| format!("reading config {}", path.display()))?,
        )?,
        None => RawConfig::default(),
    };
    Ok((raw, directory, path))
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

#[cfg(test)]
mod tests;
