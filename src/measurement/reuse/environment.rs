//! What tools read outside the input fingerprint: rust-analyzer and its
//! surroundings for tools that read semantic identity, and Git itself for
//! tools that read history. Each is asked at most once per run.
use std::cell::OnceCell;
use std::process::Command;
use std::time::Duration;

use crate::config::LensConfig;
use crate::util::stable_hash;

pub(super) struct Environment<'a> {
    config: &'a LensConfig,
    /// The snapshot's toolchain versions.
    toolchain: serde_json::Value,
    semantic: OnceCell<Option<String>>,
    history: OnceCell<Option<String>>,
}

impl<'a> Environment<'a> {
    pub(super) fn new(config: &'a LensConfig, toolchain: serde_json::Value) -> Self {
        Self {
            config,
            toolchain,
            semantic: OnceCell::new(),
            history: OnceCell::new(),
        }
    }

    /// The digest of what a tool reads outside the fingerprint: semantic
    /// identity's surroundings with `semantic`, Git with `history`. `None`
    /// when a part it reads is unknown.
    pub(super) fn digest(&self, semantic: bool, history: bool) -> Option<String> {
        let semantic = if semantic {
            let known = self.semantic.get_or_init(|| {
                crate::semantic::surroundings_digest(self.config, self.toolchain.clone())
            });
            known.as_deref()?
        } else {
            ""
        };
        let history = if history {
            self.history.get_or_init(|| git(self.config)).as_deref()?
        } else {
            ""
        };
        Some(stable_hash(&format!("{semantic}\0{history}")))
    }
}

/// Git's version, its effective configuration and the `GIT_*` environment:
/// what decides how Git writes the history of the fingerprinted `HEAD`.
fn git(config: &LensConfig) -> Option<String> {
    let version = git_output(config, &["--version"])?;
    let configuration = git_output(config, &["config", "--list", "-z"])?;
    let environment = std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            name.starts_with("GIT_")
                .then(|| format!("{name}={}", value.to_string_lossy()))
        })
        .collect::<std::collections::BTreeSet<_>>();
    let material = serde_json::json!([version, configuration, environment]);
    Some(stable_hash(&material.to_string()))
}

fn git_output(config: &LensConfig, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(&config.project_root);
    crate::command_runner::checked_output(&mut command, Duration::from_secs(10))
        .ok()
        .map(|output| output.stdout)
}

/// The rqlens build producing evidence ([`crate::util::build_identity`]).
pub(super) fn build() -> &'static str {
    crate::util::build_identity()
}
