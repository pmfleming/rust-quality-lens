use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::config::{LensConfig, SemanticIdentityMode};
use crate::facts::{DependencyReferenceFact, FileFacts, ResolvedDependencyFact};
use crate::measurement::InputSnapshot;
use crate::util::{canonical_key, normalize_slashes};

mod cache;
mod candidates;
mod cfg;
mod definitions;
pub(crate) mod expansion;
mod gaps;
mod lsp;
mod project;
#[cfg(test)]
use candidates::semantic_candidates;
use definitions::{DefinitionIndex, resolved_definitions};
pub(crate) use gaps::is_gap;
use lsp::{
    Answer, DefinitionLocation, LspClient, Position, analyzer_configuration, file_uri, uri_path,
};
#[cfg(test)]
use lsp::{definition_location, percent_decode, percent_encode};
use project::detached_rust_project;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct IdentityResolutionSummary {
    pub(crate) mode: SemanticIdentityMode,
    pub(crate) backend: String,
    pub(crate) available: bool,
    pub(crate) complete: bool,
    pub(crate) cache_hit: bool,
    pub(crate) reference_count: usize,
    pub(crate) resolved_count: usize,
    pub(crate) local_definition_count: usize,
    pub(crate) external_definition_count: usize,
    pub(crate) unresolved_count: usize,
    pub(crate) unresolved_by_status: BTreeMap<String, usize>,
    /// Candidate references left out as in code the measured target does not
    /// compile: outside the measurement, not asked and not gaps.
    #[serde(default)]
    pub(crate) inactive_reference_count: usize,
    /// [`Self::inactive_reference_count`] by the condition that excludes them.
    #[serde(default)]
    pub(crate) inactive_conditions: BTreeMap<String, usize>,
    /// The target, features and `cfg(test)` the references were judged for.
    #[serde(default)]
    pub(crate) cfg_scope: String,
    /// Whether the analyzer ran with the project's build scripts and
    /// procedural macros built.
    #[serde(default)]
    pub(crate) macros_built: bool,
    /// Unresolved references of the weaker class ([`gaps`]): counted in
    /// `unresolved_count`, but not making the evidence partial.
    #[serde(default)]
    pub(crate) unresolved_without_macros_count: usize,
    /// Their sites, `path:line:column name`.
    #[serde(default)]
    pub(crate) unresolved_without_macros: Vec<String>,
    /// References rust-analyzer answered for that make the evidence
    /// partial ([`gaps::is_gap`]), counted exactly.
    #[serde(default)]
    pub(crate) unresolved_gap_count: usize,
    /// The first [`gaps::GAP_SITE_LIMIT`] of their sites, `path:line:column
    /// name (status)`.
    #[serde(default)]
    pub(crate) unresolved_gap_sites: Vec<String>,
    pub(crate) duration_ms: u128,
    pub(crate) analyzer_version: Option<String>,
    pub(crate) reason: Option<String>,
}

/// Version of the syntax fallback's reading of paths into dependency edges
/// (`facts::graph`), published as `semantic_identity.syntax_fallback_version`
/// with evidence whose graph it made. Version 2: a path from `crate`,
/// `self` or `super` names its longest measured module prefix, an ancestor
/// or the crate root included, counted from the inline module it is written
/// in and from where a `#[path]` file is mounted; version 1 named no
/// ancestor of the writing module through `super::` and never the crate
/// root.
pub(crate) const SYNTAX_FALLBACK_VERSION: u64 = 2;

impl IdentityResolutionSummary {
    pub(crate) fn disabled(mode: SemanticIdentityMode, reference_count: usize) -> Self {
        Self {
            mode,
            backend: "syntax_fallback".to_string(),
            available: false,
            complete: reference_count == 0,
            cache_hit: false,
            reference_count,
            resolved_count: 0,
            local_definition_count: 0,
            external_definition_count: 0,
            unresolved_count: reference_count,
            unresolved_by_status: if reference_count == 0 {
                BTreeMap::new()
            } else {
                BTreeMap::from([("resolution_not_run".into(), reference_count)])
            },
            inactive_reference_count: 0,
            inactive_conditions: BTreeMap::new(),
            cfg_scope: String::new(),
            macros_built: false,
            unresolved_without_macros_count: 0,
            unresolved_without_macros: Vec::new(),
            unresolved_gap_count: 0,
            unresolved_gap_sites: Vec::new(),
            duration_ms: 0,
            analyzer_version: None,
            reason: (reference_count > 0).then(|| {
                if mode == SemanticIdentityMode::Disabled {
                    "semantic identity resolution was disabled".to_string()
                } else {
                    "rust-analyzer resolution was unavailable".to_string()
                }
            }),
        }
    }

    pub(crate) fn apply_confidence(
        &self,
        confidence: &mut crate::measurement::MeasurementConfidence,
    ) {
        confidence.insert("semantic_identity", self.to_json());
        if !self.complete {
            confidence.mark_partial(&format!(
                "semantic identity is incomplete: {}",
                self.reason.as_deref().unwrap_or("unresolved references")
            ));
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or_else(|_| json!({}));
        if let Some(object) = value.as_object_mut() {
            // Execution diagnostics are logged, not semantic measurement inputs.
            // Keep them in the native/cache structure without making identical
            // cold and warm analysis results differ on the artifact wire.
            object.remove("cache_hit");
            object.remove("duration_ms");
            let percent = if self.reference_count == 0 {
                100.0
            } else {
                crate::util::round2(
                    self.resolved_count as f64 * 100.0 / self.reference_count as f64,
                )
            };
            object.insert("resolution_percent".to_string(), Value::from(percent));
            object.insert(
                "resolution_scope".to_string(),
                json!("collected_dependency_references_only_not_inventory_completeness"),
            );
            if self.backend == "syntax_fallback" {
                let version = SYNTAX_FALLBACK_VERSION;
                object.insert("syntax_fallback_version".to_string(), json!(version));
            }
            // Rows keep scalars: the conditions as text, `condition: count; …`.
            let conditions = self.inactive_conditions.iter();
            let conditions = conditions.map(|(condition, count)| format!("{condition}: {count}"));
            let conditions = conditions.collect::<Vec<_>>().join("; ");
            object.insert("inactive_conditions".to_string(), json!(conditions));
            let sites = self.unresolved_without_macros.join(", ");
            object.insert("unresolved_without_macros".to_string(), json!(sites));
            if self.unresolved_without_macros_count > 0 {
                let note = json!(gaps::NOTE);
                object.insert("unresolved_without_macros_note".to_string(), note);
            }
            let sites = self.unresolved_gap_sites.join(", ");
            object.insert("unresolved_gap_sites".to_string(), json!(sites));
        }
        value
    }
}

/// Resolves the dependency references of `facts`, extracted from the inputs
/// of `snapshot`, reusing the cached resolution of the same inputs.
pub(crate) fn resolve(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    facts: &mut [FileFacts],
) -> Result<IdentityResolutionSummary> {
    resolve_with(config, snapshot, facts, &cache::Store::user())
}

/// [`resolve`] with the cache entries in `store`.
fn resolve_with(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    facts: &mut [FileFacts],
    store: &cache::Store,
) -> Result<IdentityResolutionSummary> {
    let mut resolving = crate::runs::phase("semantic-identity");
    let summary = resolve_inner(config, snapshot, facts, store)?;
    resolving.detail(if summary.cache_hit {
        "cache hit"
    } else {
        "cache miss"
    });
    drop(resolving);
    eprintln!(
        "semantic identity execution: cache_hit={}, duration_ms={}",
        summary.cache_hit, summary.duration_ms
    );
    if summary.unresolved_without_macros_count > 0 {
        eprintln!(
            "semantic identity: {} {}",
            summary.unresolved_without_macros_count,
            gaps::NOTE
        );
    }
    Ok(summary)
}

/// Leaves out the references in code the measured target does not compile
/// ([`mod@cfg`]), resolves the others and says which were left out.
fn resolve_inner(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    facts: &mut [FileFacts],
    store: &cache::Store,
) -> Result<IdentityResolutionSummary> {
    let metadata = config.cargo_metadata.iter().chain(&config.source_metadata);
    let timeout = Duration::from_secs(config.identity_timeout_seconds);
    let target = cfg::Target::of(&config.project_root, timeout, metadata);
    cfg::mark_inactive(&config.project_root, facts, &target);
    let (candidates, inactive) = candidates::semantic_candidates_and_inactive(facts);
    let mut summary = resolve_active(config, snapshot, facts, store, candidates)?;
    summary.inactive_reference_count = inactive.values().sum();
    summary.inactive_conditions = inactive;
    summary.cfg_scope = target.scope();
    summary.macros_built = summary.available && config.builds_macros();
    summary.unresolved_without_macros = gaps::sites_without_macros(&config.project_root, facts);
    summary.unresolved_without_macros_count = summary.unresolved_without_macros.len();
    if summary.available {
        // From the results in `facts`, so a cache hit lists them as a miss does.
        let (count, sites) = gaps::gap_sites(&config.project_root, facts);
        summary.reason = (count > 0).then(|| gaps::reason(count));
        summary.unresolved_gap_count = count;
        summary.unresolved_gap_sites = sites;
    }
    enforce_required(config, summary)
}

/// The tests of `facts` in code the target Cargo builds for here does not
/// compile ([`mod@cfg`], with `cfg(test)` set), by path and line, each with
/// the condition that excludes it: a test command on this host never runs
/// them. `rustc` is asked within `timeout`.
pub(crate) fn inactive_tests(
    config: &LensConfig,
    facts: &[FileFacts],
    timeout: Duration,
) -> BTreeMap<(String, usize), String> {
    let metadata = config.cargo_metadata.iter().chain(&config.source_metadata);
    let target = cfg::Target::of(&config.project_root, timeout, metadata);
    cfg::inactive_tests(&config.project_root, facts, &target)
}

/// Resolves `candidates`, reusing the cached resolution of the same inputs.
fn resolve_active(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    facts: &mut [FileFacts],
    store: &cache::Store,
    candidates: Vec<Vec<DependencyReferenceFact>>,
) -> Result<IdentityResolutionSummary> {
    let reference_count = candidates.iter().map(Vec::len).sum();
    if config.identity_resolution == SemanticIdentityMode::Disabled || reference_count == 0 {
        return Ok(IdentityResolutionSummary::disabled(
            config.identity_resolution,
            reference_count,
        ));
    }
    let analyzer_version = analyzer_version(config);
    let key = cache_key(
        config,
        snapshot,
        facts,
        &candidates,
        analyzer_version.as_deref(),
    );
    // Without the lock a second process may resolve the same inputs too;
    // entries are replaced whole, so that costs only time.
    let _lock = key.as_ref().and_then(|key| store.lock(key).ok());
    if let Some(mut summary) = key
        .as_ref()
        .and_then(|key| store.restore(key, facts, &candidates))
    {
        summary.mode = config.identity_resolution;
        return Ok(summary);
    }
    let summary = analyze(config, facts, candidates, analyzer_version)?;
    // Never store a resolution of sources that changed while they were analysed.
    if let Some(key) = &key
        && summary.available
        && cache::cacheable(&summary)
        && sources_unchanged(config, snapshot.sources())
        && let Err(error) = store.store(key, facts, &summary)
    {
        eprintln!("semantic identity cache entry not written: {error:#}");
    }
    Ok(summary)
}

/// The cache key of resolving `candidates` of `facts` on the inputs of
/// `snapshot` with the analyzer settings resolution would send.
fn cache_key(
    config: &LensConfig,
    snapshot: &InputSnapshot,
    facts: &[FileFacts],
    candidates: &[Vec<DependencyReferenceFact>],
    analyzer_version: Option<&str>,
) -> Option<cache::Key> {
    let inputs = cache::Inputs {
        sources: snapshot.sources(),
        files: snapshot.files(),
        toolchain: serde_json::to_value(&snapshot.toolchain).ok()?,
        analyzer_version,
        settings: analyzer_configuration(config, None),
        projects: lsp::cargo_projects(config, facts),
        local_roots: definitions::local_roots(config),
    };
    cache::key(config, inputs, facts, candidates)
}

/// The digest of what identity resolution with the snapshot's `toolchain`
/// reads besides the project's files and facts, which the input fingerprint
/// covers: the analyzer, sysroot, environment and Cargo configuration of the
/// cache key. `None` when the analyzer version or the sysroot is unknown.
pub(crate) fn surroundings_digest(config: &LensConfig, toolchain: Value) -> Option<String> {
    if config.identity_resolution == SemanticIdentityMode::Disabled {
        return Some("disabled".into());
    }
    let settings = analyzer_configuration(config, None);
    let version = analyzer_version(config);
    cache::surroundings_digest(config, toolchain, version.as_deref(), settings)
}

/// Starts rust-analyzer and resolves every candidate before one deadline.
fn analyze(
    config: &LensConfig,
    facts: &mut [FileFacts],
    candidates: Vec<Vec<DependencyReferenceFact>>,
    analyzer_version: Option<String>,
) -> Result<IdentityResolutionSummary> {
    let reference_count = candidates.iter().map(Vec::len).sum();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(config.identity_timeout_seconds);
    let linked_project = detached_rust_project(config, facts)?;
    let mut loading = crate::runs::phase("semantic-load");
    let started_client = LspClient::start(config, facts, linked_project.as_deref(), deadline);
    loading.detail(if started_client.is_ok() {
        "ready"
    } else {
        "unavailable"
    });
    drop(loading);
    let mut client = match started_client {
        Ok(client) => client,
        Err(error) => {
            return Ok(unavailable_summary(
                config,
                reference_count,
                analyzer_version,
                error,
            ));
        }
    };
    let mut querying = crate::runs::phase("semantic-queries");
    let mut path_index = DefinitionIndex::new(config, facts);
    let counts = resolve_candidates(
        config,
        facts,
        candidates,
        &mut path_index,
        &mut client,
        deadline,
    );
    client.shutdown();
    querying.detail(counts.requests());
    drop(querying);
    Ok(counts.summary(
        config.identity_resolution,
        reference_count,
        started.elapsed(),
        analyzer_version,
    ))
}

#[derive(Default)]
struct ResolutionCounts {
    resolved: usize,
    local: usize,
    external: usize,
    unresolved: usize,
    /// Of `unresolved`, those of the weaker class.
    without_macros: usize,
    unresolved_by_status: BTreeMap<String, usize>,
}

impl ResolutionCounts {
    fn record(&mut self, fact: &ResolvedDependencyFact) {
        match fact.status.as_str() {
            "resolved_local" => {
                self.resolved += 1;
                self.local += 1;
            }
            "resolved_external" => {
                self.resolved += 1;
                self.external += 1;
            }
            status => {
                self.unresolved += 1;
                self.without_macros += usize::from(status == gaps::UNRESOLVED_WITHOUT_MACROS);
                *self
                    .unresolved_by_status
                    .entry(status.to_string())
                    .or_default() += 1;
            }
        }
    }

    /// Definition requests sent, how many of those timed out, and how many
    /// references were not sent because the deadline had passed.
    fn requests(&self) -> String {
        let count = |matches: fn(&str) -> bool| -> usize {
            let statuses = self.unresolved_by_status.iter();
            statuses
                .filter(|(status, _)| matches(status))
                .map(|(_, count)| count)
                .sum()
        };
        let skipped = count(|status| status == "timeout");
        let timed_out =
            count(|status| status.starts_with("error:") && status.ends_with("timed out"));
        let sent = self.resolved + self.unresolved - skipped;
        format!("{sent} requests, {timed_out} timed out, {skipped} skipped at the deadline")
    }

    fn summary(
        self,
        mode: SemanticIdentityMode,
        reference_count: usize,
        duration: Duration,
        analyzer_version: Option<String>,
    ) -> IdentityResolutionSummary {
        IdentityResolutionSummary {
            mode,
            backend: "rust_analyzer".to_string(),
            available: true,
            complete: self.unresolved == self.without_macros,
            cache_hit: false,
            reference_count,
            resolved_count: self.resolved,
            local_definition_count: self.local,
            external_definition_count: self.external,
            unresolved_count: self.unresolved,
            unresolved_by_status: self.unresolved_by_status,
            inactive_reference_count: 0,
            inactive_conditions: BTreeMap::new(),
            cfg_scope: String::new(),
            macros_built: false,
            unresolved_without_macros_count: 0,
            unresolved_without_macros: Vec::new(),
            unresolved_gap_count: 0,
            unresolved_gap_sites: Vec::new(),
            duration_ms: duration.as_millis(),
            analyzer_version,
            reason: (self.unresolved > self.without_macros)
                .then(|| gaps::reason(self.unresolved - self.without_macros)),
        }
    }
}

fn unavailable_summary(
    config: &LensConfig,
    reference_count: usize,
    analyzer_version: Option<String>,
    error: anyhow::Error,
) -> IdentityResolutionSummary {
    let mut summary =
        IdentityResolutionSummary::disabled(config.identity_resolution, reference_count);
    summary.reason = Some(error.to_string());
    summary.analyzer_version = analyzer_version;
    summary
}

/// Resolves every candidate through `client`, requests pipelined, and
/// records the results in reference order.
fn resolve_candidates(
    config: &LensConfig,
    facts: &mut [FileFacts],
    candidates: Vec<Vec<DependencyReferenceFact>>,
    path_index: &mut DefinitionIndex,
    client: &mut LspClient,
    deadline: Instant,
) -> ResolutionCounts {
    let mut positions = Vec::new();
    for (fact, references) in facts.iter().zip(&candidates) {
        let uri = file_uri(&absolute_path(config, &fact.path));
        positions.extend(references.iter().map(|reference| Position {
            uri: uri.clone(),
            line: reference.line.saturating_sub(1),
            character: reference.column,
        }));
    }
    let mut answers = client.definitions(&positions, deadline).into_iter();
    let mut counts = ResolutionCounts::default();
    for (fact, references) in facts.iter_mut().zip(candidates) {
        fact.graph.resolved_dependencies = references
            .iter()
            .zip(answers.by_ref())
            .map(|(reference, answer)| match answer {
                Answer::Located(locations) => {
                    resolved_definitions(reference, locations, path_index)
                }
                Answer::Failed(error) => unresolved(reference, &format!("error: {error}")),
                Answer::Skipped => unresolved(reference, "timeout"),
            })
            .map(|resolved| gaps::classify(resolved, config.builds_macros()))
            .inspect(|resolved| counts.record(resolved))
            .collect();
    }
    counts
}

fn enforce_required(
    config: &LensConfig,
    summary: IdentityResolutionSummary,
) -> Result<IdentityResolutionSummary> {
    if config.identity_resolution == SemanticIdentityMode::Required && !summary.complete {
        bail!(
            "semantic identity resolution is required but incomplete: {}",
            summary.reason.as_deref().unwrap_or("unknown reason")
        );
    }
    Ok(summary)
}

fn unresolved(
    reference: &crate::facts::DependencyReferenceFact,
    status: &str,
) -> ResolvedDependencyFact {
    ResolvedDependencyFact {
        raw_path: reference.raw_path.clone(),
        line: reference.line,
        column: reference.column,
        status: status.to_string(),
        backend: "syntax_fallback".to_string(),
        target_path: None,
        target_module_id: None,
        target_module_key: None,
        symbol_identity: None,
    }
}

/// The analyzer's version line, asked within the identity timeout like the
/// resolution it labels: it keys the semantic cache and the reuse basis.
fn analyzer_version(config: &LensConfig) -> Option<String> {
    crate::command_runner::checked_output(
        Command::new(&config.rust_analyzer)
            .arg("--version")
            .current_dir(&config.project_root),
        Duration::from_secs(config.identity_timeout_seconds),
    )
    .ok()
    .map(|output| output.stdout)
    .map(|version| version.trim().to_string())
}

/// Whether the sources still have the digest the cache key comes from, so
/// that no entry is stored for sources that changed while they were analysed.
fn sources_unchanged(config: &LensConfig, sources: Option<&str>) -> bool {
    let mut computing = crate::runs::phase("fingerprint-recheck");
    computing.detail("semantic cache write, sources only");
    let current = config.source_fingerprint();
    current["complete"] == true && current["digest"].as_str() == sources
}

fn absolute_path(config: &LensConfig, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        config.project_root.join(path)
    }
}

/// Resolves `facts` as a run on the current inputs of `config` would, with
/// the cache entries in `store`.
#[cfg(test)]
fn resolve_current(
    config: &LensConfig,
    store: &cache::Store,
    facts: &mut [FileFacts],
) -> Result<IdentityResolutionSummary> {
    let snapshot = InputSnapshot::capture(config);
    resolve_with(config, &snapshot, facts, store)
}

/// The cache key of `facts` on the current inputs of `config`, for an
/// analyzer reporting `analyzer_version`.
#[cfg(test)]
fn current_key(
    config: &LensConfig,
    facts: &[FileFacts],
    analyzer_version: Option<&str>,
) -> Option<cache::Key> {
    let snapshot = InputSnapshot::capture(config);
    let candidates = semantic_candidates(facts);
    cache_key(config, &snapshot, facts, &candidates, analyzer_version)
}

/// Whether `rust-analyzer` runs here: tests that need it pass without it.
/// A slow answer is still an answer, so a busy machine does not skip them.
#[cfg(test)]
fn analyzer_available() -> bool {
    let mut version = Command::new("rust-analyzer");
    version.arg("--version");
    crate::command_runner::checked_output(&mut version, crate::command_runner::DEFAULT_TIMEOUT)
        .is_ok()
}

#[cfg(test)]
#[path = "semantic_macro_tests.rs"]
mod macro_tests;

#[cfg(test)]
mod tests;
