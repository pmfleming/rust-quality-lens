//! The semantic identity cache: resolutions stored by a key of what
//! rust-analyzer's answers depend on (see [`key()`]), as files under the user
//! cache directory, so that another output directory or another checkout
//! of the same content reuses them.
//!
//! An entry is one file named by its project tag and key digest: a header
//! line (format, second key digest, payload digest, and the checkout it is
//! bound to, if any) and a payload line (the summary and each candidate's
//! result in reference order). Files are written to a temporary name and
//! renamed, so a reader sees a whole entry or none; an entry whose header
//! does not match is a miss. A hit sets the entry's modification time,
//! and each project keeps its [`ENTRIES_PER_PROJECT`] most recently used.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::IdentityResolutionSummary;
use crate::facts::{DependencyReferenceFact, FileFacts, ResolvedDependencyFact};
use crate::util::{FileLock, lock_file, stable_hash};

mod key;
use key::{FORMAT, Places};
pub(super) use key::{Inputs, Key, key, surroundings_digest};

/// Entries kept per project, the least recently used removed first.
pub(super) const ENTRIES_PER_PROJECT: usize = 8;
const EXTENSION: &str = "entry";

/// Whether `summary` may be stored: none of its references was cut short
/// by the deadline or failed with an error, which a later run may not see.
pub(super) fn cacheable(summary: &IdentityResolutionSummary) -> bool {
    summary
        .unresolved_by_status
        .keys()
        .all(|status| status != "timeout" && !status.starts_with("error:"))
}

#[derive(Deserialize, Serialize)]
struct Header {
    format: u64,
    check: String,
    payload: String,
    /// The canonical project root, when a stored path outside the project
    /// is not covered by the key.
    checkout: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Payload {
    summary: IdentityResolutionSummary,
    references: Vec<Vec<Stored>>,
}

/// One reference's result; its path, line and column are the candidate's.
#[derive(Deserialize, Serialize)]
struct Stored {
    status: String,
    backend: String,
    target: Option<String>,
    module_id: Option<String>,
    module_key: Option<String>,
    symbol: Option<String>,
}

impl Stored {
    fn restore(
        self,
        reference: &DependencyReferenceFact,
        places: &Places,
    ) -> Option<ResolvedDependencyFact> {
        let target_path = match self.target {
            Some(target) => Some(places.restore(&target)?),
            None => None,
        };
        Some(ResolvedDependencyFact {
            raw_path: reference.raw_path.clone(),
            line: reference.line,
            column: reference.column,
            status: self.status,
            backend: self.backend,
            target_path,
            target_module_id: self.module_id,
            target_module_key: self.module_key,
            symbol_identity: self.symbol,
        })
    }
}

/// The directory of cache entries.
pub(super) struct Store {
    root: PathBuf,
}

impl Store {
    /// `semantic-identity` in rqlens's user cache directory.
    pub(super) fn user() -> Self {
        Self::at(crate::util::user_cache_root().join("semantic-identity"))
    }

    pub(super) fn at(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, key: &Key) -> PathBuf {
        let name = format!("{}-{}.{EXTENSION}", key.tag, key.digest);
        self.root.join(name)
    }

    /// Held while resolving, so that a second process with the same key
    /// waits for the first one's entry instead of resolving again.
    pub(super) fn lock(&self, key: &Key) -> Result<FileLock> {
        lock_file(&self.path(key))
    }

    /// Restores the results stored for `key` into `facts`, whose
    /// candidates are `candidates`. `None` when there is no whole, matching
    /// entry.
    pub(super) fn restore(
        &self,
        key: &Key,
        facts: &mut [FileFacts],
        candidates: &[Vec<DependencyReferenceFact>],
    ) -> Option<IdentityResolutionSummary> {
        let path = self.path(key);
        let text = fs::read_to_string(&path).ok()?;
        let (header, payload) = text.split_once('\n')?;
        let header = serde_json::from_str::<Header>(header).ok()?;
        let checkout = key.places.canonical.to_string_lossy();
        let bound_elsewhere = header.checkout.is_some_and(|root| root != checkout);
        let matches = header.format == FORMAT
            && header.check == key.check
            && header.payload == stable_hash(payload);
        if !matches || bound_elsewhere {
            return None;
        }
        let mut payload = serde_json::from_str::<Payload>(payload).ok()?;
        let restored = restored(payload.references, candidates, &key.places)?;
        if restored.len() != facts.len() {
            return None;
        }
        for (fact, resolved) in facts.iter_mut().zip(restored) {
            fact.graph.resolved_dependencies = resolved;
        }
        // The last use decides which entries eviction keeps.
        let used = fs::File::options().write(true).open(&path);
        let _ = used.and_then(|file| file.set_modified(SystemTime::now()));
        payload.summary.cache_hit = true;
        payload.summary.duration_ms = 0;
        Some(payload.summary)
    }

    /// Stores the results in `facts` under `key`, unless [`cacheable`]
    /// says no; then removes the project's least recently used entries.
    /// Returns whether an entry was written.
    pub(super) fn store(
        &self,
        key: &Key,
        facts: &[FileFacts],
        summary: &IdentityResolutionSummary,
    ) -> Result<bool> {
        if !cacheable(summary) {
            return Ok(false);
        }
        let mut bound = false;
        let references = facts
            .iter()
            .map(|fact| {
                let resolved = fact.graph.resolved_dependencies.iter();
                resolved
                    .map(|resolved| stored(resolved, key, &mut bound))
                    .collect()
            })
            .collect();
        let payload = serde_json::to_string(&Payload {
            summary: summary.clone(),
            references,
        })?;
        let header = serde_json::to_string(&Header {
            format: FORMAT,
            check: key.check.clone(),
            payload: stable_hash(&payload),
            checkout: bound.then(|| key.places.canonical.to_string_lossy().into_owned()),
        })?;
        fs::create_dir_all(&self.root)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        write!(temporary, "{header}\n{payload}")?;
        temporary.persist(self.path(key))?;
        self.evict(&key.tag);
        Ok(true)
    }

    /// Removes all but the [`ENTRIES_PER_PROJECT`] most recently used
    /// entries tagged `tag`, with their lock files.
    fn evict(&self, tag: &str) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let prefix = format!("{tag}-");
        let mut tagged = entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(&prefix) && name.ends_with(&format!(".{EXTENSION}"))
            })
            .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
            .collect::<Vec<_>>();
        tagged.sort_by(|left, right| right.cmp(left));
        for (_, path) in tagged.into_iter().skip(ENTRIES_PER_PROJECT) {
            let _ = fs::remove_file(&path);
            let mut lock = path;
            lock.add_extension("lock");
            let _ = fs::remove_file(lock);
        }
    }
}

/// `resolved` as stored: its target path placed relative to the project
/// when inside it. A target outside the project and every root the key
/// covers sets `bound`.
fn stored(resolved: &ResolvedDependencyFact, key: &Key, bound: &mut bool) -> Stored {
    let target = resolved.target_path.as_deref().map(|target| {
        let placed = key.places.place(Path::new(target));
        let covered = key
            .covered
            .iter()
            .any(|root| Path::new(target).starts_with(root));
        *bound |= placed.starts_with("a:") && !covered;
        placed
    });
    Stored {
        status: resolved.status.clone(),
        backend: resolved.backend.clone(),
        target,
        module_id: resolved.target_module_id.clone(),
        module_key: resolved.target_module_key.clone(),
        symbol: resolved.symbol_identity.clone(),
    }
}

/// The stored results as facts, file by file; `None` unless every file
/// and reference has its result.
fn restored(
    stored: Vec<Vec<Stored>>,
    candidates: &[Vec<DependencyReferenceFact>],
    places: &Places,
) -> Option<Vec<Vec<ResolvedDependencyFact>>> {
    if stored.len() != candidates.len() {
        return None;
    }
    stored
        .into_iter()
        .zip(candidates)
        .map(|(stored, references)| {
            if stored.len() != references.len() {
                return None;
            }
            let pairs = stored.into_iter().zip(references);
            pairs
                .map(|(stored, reference)| stored.restore(reference, places))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests;
