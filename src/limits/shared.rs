//! `[[limits.shared_modules]]`: modules a project shares on purpose. A named
//! module that has no dependencies of its own beyond its allowance, so that
//! all of its locality risk comes from its users, counts as 100 in its
//! class's mean-locality limit and is not reported below the per-module
//! limit. Its measured score is unchanged everywhere else. Every entry is
//! reported on every run, whether it applied or not; none fails a command by
//! itself.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

use super::measurements::Module;
use super::{Config, find};

/// The key of the list in `[limits]`.
pub(super) const KEY: &str = "shared_modules";

/// One `[[limits.shared_modules]]` entry.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SharedModule {
    /// The module's id, as the `locality` table's `module_id` gives it.
    pub(crate) module: String,
    /// Why it is shared on purpose.
    pub(crate) reason: String,
}

/// The entries of `[[limits.shared_modules]]`, in the order written.
pub(super) fn parse(value: toml::Value) -> Result<Vec<SharedModule>, String> {
    value
        .try_into()
        .map_err(|error| format!("limits.{KEY}: {error}"))
}

/// Every entry names one module and gives a reason; no module twice.
pub(super) fn validate(entries: &[SharedModule]) -> Result<()> {
    let mut named = BTreeSet::new();
    for entry in entries {
        if entry.module.trim().is_empty() {
            bail!("limits.{KEY}: module must not be blank");
        }
        if entry.reason.trim().is_empty() {
            bail!(
                "limits.{KEY}: the reason for {} must not be blank",
                entry.module
            );
        }
        if !named.insert(entry.module.as_str()) {
            bail!("limits.{KEY} names {} twice", entry.module);
        }
    }
    Ok(())
}

pub(super) fn schema() -> Value {
    json!({
        "type": "array", "default": [],
        "description": "Modules shared on purpose. A named module with no dependencies of its own beyond its allowance (5, or 8 for an entry point) counts as 100 in its class's mean module locality, so its users are excused; one with more counts in full. Every entry warns on every run.",
        "items": {
            "type": "object", "additionalProperties": false, "required": ["module", "reason"],
            "properties": {
                "module": {"type": "string", "pattern": "\\S", "description": "The module's id, as the locality table's module_id gives it; no wildcards."},
                "reason": {"type": "string", "pattern": "\\S", "description": "Why the module is shared on purpose."}
            }
        }
    })
}

/// What became of one entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    /// It counts as 100 in its class's mean.
    Applied,
    /// It has dependencies of its own beyond its allowance: counts in full.
    Refused,
    /// Its score already meets the per-module limit: nothing to excuse.
    NotNeeded,
    /// No measured module has the id.
    Unmeasured,
}

/// One entry judged against the locality evidence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Acceptance {
    pub(crate) module: String,
    pub(crate) reason: String,
    pub(crate) state: State,
    /// The module as measured; absent when no measured module has the id.
    #[serde(flatten)]
    pub(crate) measured: Option<Module>,
    /// The per-module limit of its class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) standard: Option<f64>,
    /// Points its class's mean is excused: 100 minus its score when the
    /// acceptance applied, otherwise 0.
    pub(crate) excused: f64,
}

/// Each entry of `config` judged against the measured `modules`.
pub(super) fn judge(config: &Config, modules: &[Module]) -> Vec<Acceptance> {
    let per_module = find("soft_min_module_locality_score");
    let judged = config.shared_modules().iter().map(|entry| {
        let measured = modules.iter().find(|module| module.id == entry.module);
        let standard = measured.and_then(|module| config.effective(module.class, per_module?));
        let state = match (measured, standard) {
            (None, _) => State::Unmeasured,
            (Some(module), Some(standard)) if module.score >= standard => State::NotNeeded,
            (Some(module), _) if module.dependencies > module.allowance => State::Refused,
            (Some(_), _) => State::Applied,
        };
        let excused = match (state, measured) {
            (State::Applied, Some(module)) => module.shortfall,
            _ => 0.0,
        };
        Acceptance {
            module: entry.module.clone(),
            reason: entry.reason.clone(),
            state,
            measured: measured.cloned(),
            standard,
            excused,
        }
    });
    judged.collect()
}

/// The modules whose acceptance applied.
pub(super) fn applied(acceptances: &[Acceptance]) -> BTreeSet<String> {
    let applied = acceptances
        .iter()
        .filter(|entry| entry.state == State::Applied);
    applied.map(|entry| entry.module.clone()).collect()
}

impl Acceptance {
    /// The line `verify`, `check` and `enforce` print for the entry.
    pub(super) fn line(&self) -> String {
        let module = &self.module;
        match (self.state, &self.measured, self.standard) {
            (State::Applied, Some(measured), _) => format!(
                "limits: locality accepts {module} as a shared module ({} users, {} points excused): {}",
                measured.users, self.excused, self.reason
            ),
            (State::Refused, Some(measured), _) => format!(
                "limits: locality refuses {module} as a shared module: it has {} dependencies of its own where {} are allowed, so it counts in full",
                measured.dependencies, measured.allowance
            ),
            (State::NotNeeded, Some(measured), Some(standard)) => format!(
                "limits: locality does not need {module} as a shared module: its score {} already meets the per-module standard {standard}, so nothing is excused and the entry can be removed",
                measured.score
            ),
            _ => format!(
                "limits: locality cannot accept {module} as a shared module: it names no measured module (renamed, removed or a typo)"
            ),
        }
    }
}

#[cfg(test)]
mod tests;
