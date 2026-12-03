//! `[verification]`: what `verify` and `enforce` run, and how.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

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
    pub(super) fn normalized(mut self) -> Self {
        self.timeout_seconds = self.timeout_seconds.max(1);
        self.flaky_test_runs = self.flaky_test_runs.max(1);
        self.fuzz_seconds = self.fuzz_seconds.max(1);
        self
    }

    pub(super) fn validate(&self) -> Result<()> {
        crate::lint_profiles::validate_selection(self.lint_profile.as_deref())?;
        anyhow::ensure!(
            self.public_api_backend
                .as_deref()
                .is_none_or(|backend| matches!(backend, "cargo-public-api" | "rustdoc-json-v1")),
            "unsupported verification.public_api_backend"
        );
        validate_sanitizers(&self.sanitizers)?;
        validate_unused_dependency_backend(&self.unused_dependency_backend)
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

pub(super) fn validate_unused_dependency_backend(backend: &str) -> Result<()> {
    if matches!(backend, "cargo-shear" | "cargo-udeps" | "cargo-machete") {
        Ok(())
    } else {
        bail!(
            "unsupported unused dependency backend {backend}; expected cargo-shear, cargo-udeps, or cargo-machete"
        )
    }
}

pub(super) fn validate_sanitizers(sanitizers: &[String]) -> Result<()> {
    for sanitizer in sanitizers {
        if !matches!(sanitizer.as_str(), "address" | "leak" | "memory" | "thread") {
            bail!("unsupported sanitizer {sanitizer}; expected address, leak, memory, or thread");
        }
    }
    Ok(())
}
