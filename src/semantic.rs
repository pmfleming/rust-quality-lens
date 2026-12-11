use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::config::{LensConfig, SemanticIdentityMode};
use crate::facts::{DependencyReferenceFact, FileFacts, ResolvedDependencyFact};
use crate::util::{canonical_key, lock_file, normalize_slashes};

mod definitions;
pub(crate) mod expansion;
mod lsp;
mod project;
use definitions::{DefinitionIndex, resolved_definitions};
use lsp::{DefinitionLocation, LspClient, analyzer_configuration, file_uri, uri_path};
#[cfg(test)]
use lsp::{definition_location, percent_decode, percent_encode};
use project::detached_rust_project;

const CACHE_VERSION: u64 = 19;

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
    pub(crate) duration_ms: u128,
    pub(crate) analyzer_version: Option<String>,
    pub(crate) reason: Option<String>,
}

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
        confidence: &mut crate::contracts::MeasurementConfidence,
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
        }
        value
    }
}

struct IdentityCache {
    summary: IdentityResolutionSummary,
    resolved_by_path: BTreeMap<String, Vec<ResolvedDependencyFact>>,
}

const CACHE_TOOL: &str = "semantic-identity";

/// Resolves the dependency references of `facts`. `sources` is the source
/// digest of the input snapshot they were extracted from, when complete.
pub(crate) fn resolve(
    config: &LensConfig,
    sources: Option<&str>,
    facts: &mut [FileFacts],
) -> Result<IdentityResolutionSummary> {
    let mut resolving = crate::runs::phase("semantic-identity");
    let summary = resolve_inner(config, sources, facts)?;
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
    Ok(summary)
}

fn resolve_inner(
    config: &LensConfig,
    sources: Option<&str>,
    facts: &mut [FileFacts],
) -> Result<IdentityResolutionSummary> {
    let candidates = semantic_candidates(facts);
    let reference_count = candidates.iter().map(Vec::len).sum();
    if config.identity_resolution == SemanticIdentityMode::Disabled || reference_count == 0 {
        return Ok(IdentityResolutionSummary::disabled(
            config.identity_resolution,
            reference_count,
        ));
    }
    let _cache_lock = lock_file(&cache_path(config))?;
    let analyzer_version = analyzer_version(config);
    let fingerprint = fingerprint(config, sources, facts, analyzer_version.as_deref());
    if let Some(summary) = fingerprint
        .as_deref()
        .and_then(|key| restore_cache(config, facts, key))
    {
        return enforce_required(config, summary);
    }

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
            return unavailable_summary(config, reference_count, analyzer_version, error);
        }
    };
    let mut querying = crate::runs::phase("semantic-queries");
    let path_index = DefinitionIndex::new(config, facts);
    let counts = resolve_candidates(
        config,
        facts,
        candidates,
        &path_index,
        &mut client,
        deadline,
    );
    client.shutdown();
    querying.detail(counts.requests());
    drop(querying);

    let summary = counts.summary(
        config.identity_resolution,
        reference_count,
        started.elapsed(),
        analyzer_version,
    );
    if let Some(fingerprint) = fingerprint {
        write_cache(config, sources, facts, &fingerprint, &summary)?;
    }
    enforce_required(config, summary)
}

#[derive(Default)]
struct ResolutionCounts {
    resolved: usize,
    local: usize,
    external: usize,
    unresolved: usize,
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
            complete: self.unresolved == 0,
            cache_hit: false,
            reference_count,
            resolved_count: self.resolved,
            local_definition_count: self.local,
            external_definition_count: self.external,
            unresolved_count: self.unresolved,
            unresolved_by_status: self.unresolved_by_status,
            duration_ms: duration.as_millis(),
            analyzer_version,
            reason: (self.unresolved > 0).then(|| {
                format!(
                    "{} dependency references were not resolved",
                    self.unresolved
                )
            }),
        }
    }
}

fn semantic_candidates(facts: &[FileFacts]) -> Vec<Vec<DependencyReferenceFact>> {
    facts
        .iter()
        .map(|fact| {
            fact.graph
                .dependency_references
                .iter()
                .filter(|reference| is_semantic_candidate(&reference.raw_path, fact, facts))
                .cloned()
                .collect()
        })
        .collect()
}

fn restore_cache(
    config: &LensConfig,
    facts: &mut [FileFacts],
    fingerprint: &str,
) -> Option<IdentityResolutionSummary> {
    let mut cached = read_cache(config, fingerprint)?;
    for fact in facts {
        fact.graph.resolved_dependencies = cached
            .resolved_by_path
            .remove(&normalize_slashes(&fact.path))
            .unwrap_or_default();
    }
    cached.summary.mode = config.identity_resolution;
    cached.summary.cache_hit = true;
    cached.summary.duration_ms = 0;
    Some(cached.summary)
}

fn unavailable_summary(
    config: &LensConfig,
    reference_count: usize,
    analyzer_version: Option<String>,
    error: anyhow::Error,
) -> Result<IdentityResolutionSummary> {
    let mut summary =
        IdentityResolutionSummary::disabled(config.identity_resolution, reference_count);
    summary.reason = Some(error.to_string());
    summary.analyzer_version = analyzer_version;
    enforce_required(config, summary)
}

fn resolve_candidates(
    config: &LensConfig,
    facts: &mut [FileFacts],
    candidates: Vec<Vec<DependencyReferenceFact>>,
    path_index: &DefinitionIndex,
    client: &mut LspClient,
    deadline: Instant,
) -> ResolutionCounts {
    let mut counts = ResolutionCounts::default();
    for (fact, references) in facts.iter_mut().zip(candidates) {
        let source_uri = file_uri(&absolute_path(config, &fact.path));
        fact.graph.resolved_dependencies = references
            .iter()
            .map(|reference| {
                resolve_reference(client, &source_uri, reference, path_index, deadline)
            })
            .inspect(|resolved| counts.record(resolved))
            .collect();
    }
    counts
}

fn resolve_reference(
    client: &mut LspClient,
    source_uri: &str,
    reference: &DependencyReferenceFact,
    path_index: &DefinitionIndex,
    deadline: Instant,
) -> ResolvedDependencyFact {
    if Instant::now() >= deadline {
        return unresolved(reference, "timeout");
    }
    match client.definition(
        source_uri,
        reference.line.saturating_sub(1),
        reference.column,
        deadline,
    ) {
        Ok(locations) => resolved_definitions(reference, locations, path_index),
        Err(error) => unresolved(reference, &format!("error: {error}")),
    }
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

fn analyzer_version(config: &LensConfig) -> Option<String> {
    crate::command_runner::checked_output(
        Command::new(&config.rust_analyzer)
            .arg("--version")
            .current_dir(&config.project_root),
        Duration::from_secs(3),
    )
    .ok()
    .map(|output| output.stdout)
    .map(|version| version.trim().to_string())
}

fn fingerprint(
    config: &LensConfig,
    sources: Option<&str>,
    facts: &[FileFacts],
    analyzer_version: Option<&str>,
) -> Option<String> {
    // The source digest includes member manifests and configuration,
    // and detects edits even when file lengths and timestamps are preserved.
    // Never cache unreadable inputs.
    let source = sources?;
    let identities = facts.iter().map(|fact| {
        json!({"path": fact.path, "module_id": fact.module_id, "module_key": fact.module_key})
    }).collect::<Vec<_>>();
    Some(crate::util::stable_hash(
        &json!({
            "cache_version": CACHE_VERSION,
            "analyzer_version": analyzer_version,
            "config": config,
            "source": source,
            "identities": identities,
        })
        .to_string(),
    ))
}

/// Whether the sources still have the digest the cache key comes from, so
/// that no entry is stored for sources that changed while they were analysed.
fn sources_unchanged(config: &LensConfig, sources: Option<&str>) -> bool {
    let mut computing = crate::runs::phase("fingerprint-recheck");
    computing.detail("semantic cache write, sources only");
    let current = config.source_fingerprint();
    current["complete"] == true && current["digest"].as_str() == sources
}

fn cache_path(config: &LensConfig) -> PathBuf {
    config.output_dir.join(CACHE_TOOL)
}

fn read_cache(config: &LensConfig, fingerprint: &str) -> Option<IdentityCache> {
    let store = crate::store::Store::open(&config.output_dir).ok()?;
    let entry = store
        .rows::<crate::schema::IdentityCache>(CACHE_TOOL)
        .ok()?
        .pop()
        .filter(|entry| entry.cache_version == CACHE_VERSION && entry.fingerprint == fingerprint)?;
    let mut resolved_by_path = BTreeMap::<String, Vec<ResolvedDependencyFact>>::new();
    for row in store
        .rows::<crate::schema::ResolvedReference>(CACHE_TOOL)
        .ok()?
    {
        resolved_by_path
            .entry(row.path)
            .or_default()
            .push(ResolvedDependencyFact {
                raw_path: row.raw_path,
                line: row.line as usize,
                column: row.column as usize,
                status: row.status,
                backend: row.backend,
                target_path: row.target_path,
                target_module_id: row.target_module_id,
                target_module_key: row.target_module_key,
                symbol_identity: row.symbol_identity,
            });
    }
    Some(IdentityCache {
        summary: serde_json::from_str(&entry.summary).ok()?,
        resolved_by_path,
    })
}

/// Stores a miss's result under `fingerprint`, unless the sources changed
/// while they were analysed.
fn write_cache(
    config: &LensConfig,
    sources: Option<&str>,
    facts: &[FileFacts],
    fingerprint: &str,
    summary: &IdentityResolutionSummary,
) -> Result<()> {
    if !sources_unchanged(config, sources) {
        return Ok(());
    }
    let references = facts
        .iter()
        .flat_map(|fact| {
            let path = normalize_slashes(&fact.path);
            fact.graph
                .resolved_dependencies
                .iter()
                .map(move |resolved| crate::schema::ResolvedReference {
                    path: path.clone(),
                    raw_path: resolved.raw_path.clone(),
                    line: resolved.line as u64,
                    column: resolved.column as u64,
                    status: resolved.status.clone(),
                    backend: resolved.backend.clone(),
                    target_path: resolved.target_path.clone(),
                    target_module_id: resolved.target_module_id.clone(),
                    target_module_key: resolved.target_module_key.clone(),
                    symbol_identity: resolved.symbol_identity.clone(),
                })
        })
        .collect::<Vec<_>>();
    let entry = crate::schema::IdentityCache {
        cache_version: CACHE_VERSION,
        fingerprint: fingerprint.to_string(),
        summary: serde_json::to_string(summary)?,
    };
    crate::store::Store::open(&config.output_dir)?.transaction(|transaction| {
        transaction.clear(CACHE_TOOL)?;
        transaction.insert(CACHE_TOOL, std::slice::from_ref(&entry))?;
        transaction.insert(CACHE_TOOL, &references)
    })
}

fn absolute_path(config: &LensConfig, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        config.project_root.join(path)
    }
}

fn reference_symbol(raw: &str) -> String {
    raw.trim_end_matches("::*")
        .trim_end_matches("::self")
        .rsplit("::")
        .next()
        .unwrap_or(raw)
        .to_string()
}

fn is_semantic_candidate(raw: &str, source: &FileFacts, facts: &[FileFacts]) -> bool {
    let raw = raw.trim_start_matches("::").trim_end_matches("::*");
    if matches!(raw, "crate" | "self" | "super") {
        return false;
    }
    let first = raw.split("::").next().unwrap_or_default();
    if matches!(first, "crate" | "self" | "super") {
        return true;
    }
    let relative = format!("{}::{first}", source.module_key);
    let local_module = facts
        .iter()
        .filter(|fact| {
            fact.package_name == source.package_name && fact.target_name == source.target_name
        })
        .any(|fact| {
            fact.module_key == relative || fact.module_key.split("::").next() == Some(first)
        });
    let workspace_library = facts.iter().any(|fact| {
        fact.target_kind == "lib"
            && fact.target_name.replace('-', "_") == first
            && (fact.package_name != source.package_name
                || fact.target_name != source.target_name
                || fact.target_kind != source.target_kind)
    });
    // A declared child may be physically shared across targets and therefore
    // have a different inventory module key. Ask the resolver, never guess its edge.
    local_module || workspace_library || source.graph.child_modules.contains(&relative)
}

fn identifier_at(path: &Path, line: usize, character: usize) -> Option<String> {
    let contents = fs::read_to_string(path).ok()?;
    let line = contents.lines().nth(line)?;
    let byte = utf16_column_to_byte(line, character);
    let bytes = line.as_bytes();
    let mut start = byte.min(bytes.len());
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = byte.min(bytes.len());
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    (start < end).then(|| line[start..end].to_string())
}

fn utf16_column_to_byte(line: &str, column: usize) -> usize {
    let mut units = 0;
    for (byte, character) in line.char_indices() {
        if units >= column {
            return byte;
        }
        units += character.len_utf16();
    }
    line.len()
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
#[path = "semantic_macro_tests.rs"]
mod macro_tests;

#[cfg(test)]
mod tests;
