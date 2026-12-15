//! Reuse of current evidence. `measure` does not produce a static tool again
//! when its published evidence is complete and was produced from the same
//! complete input fingerprint, by the same rqlens build, in the same
//! surroundings and from the same evidence of other tools: producing it again
//! would publish the same rows (`contracts/determinism.md`).
use anyhow::Result;
use std::collections::BTreeSet;

use super::InputSnapshot;
use crate::config::{LensConfig, TypeInventory};
use crate::schema::{Artifact, ArtifactBasis, ArtifactGap, EvidenceRead};
use crate::store::Transaction;
use crate::tool::MeasureTool;

mod environment;

/// Which tools a `measure` run may leave as they are, on one snapshot.
pub(crate) struct Reuse<'a> {
    config: &'a LensConfig,
    /// The snapshot's fingerprint digest, when it is complete.
    digest: Option<String>,
    enabled: bool,
    environment: environment::Environment<'a>,
}

impl<'a> Reuse<'a> {
    /// Reuse on the inputs of `snapshot`; with `enabled` false every tool is
    /// produced, and what it was produced from is still recorded.
    pub(crate) fn new(config: &'a LensConfig, snapshot: &InputSnapshot, enabled: bool) -> Self {
        let toolchain = serde_json::to_value(&snapshot.toolchain).unwrap_or_default();
        Self {
            config,
            digest: snapshot.complete_digest().map(str::to_string),
            enabled,
            environment: environment::Environment::new(config, toolchain),
        }
    }

    /// The tools of `tools`, in order, that a run must produce: all but those
    /// whose evidence is current and reads no evidence that an earlier tool
    /// of the run replaces.
    pub(crate) fn needed(
        &self,
        transaction: &Transaction<'_>,
        tools: &[MeasureTool],
    ) -> Result<Vec<MeasureTool>> {
        let mut needed: Vec<MeasureTool> = Vec::new();
        for tool in tools {
            let reads = transaction.rows::<EvidenceRead>(&tool.name())?;
            let replaced = reads
                .iter()
                .any(|read| needed.iter().any(|tool| tool.name() == read.evidence));
            if replaced || self.current(transaction, tool)?.is_none() {
                needed.push(tool.clone());
            }
        }
        Ok(needed)
    }

    /// When `tool`'s published evidence is current, the time it was measured.
    pub(crate) fn current(
        &self,
        transaction: &Transaction<'_>,
        tool: &MeasureTool,
    ) -> Result<Option<String>> {
        if !self.enabled || !is_static(self.config, tool) {
            return Ok(None);
        }
        let name = tool.name();
        let Some(artifact) = self.current_artifact(transaction, &name)? else {
            return Ok(None);
        };
        let current = self.current_basis(transaction, tool)? && reads_current(transaction, &name)?;
        Ok(current.then_some(artifact.measured_at))
    }

    /// `tool`'s artifact row when its evidence is complete, without gaps, and
    /// from the snapshot's complete fingerprint.
    fn current_artifact(
        &self,
        transaction: &Transaction<'_>,
        tool: &str,
    ) -> Result<Option<Artifact>> {
        let mut artifacts = transaction.rows::<Artifact>(tool)?;
        let Some(artifact) = artifacts.pop().filter(|_| artifacts.is_empty()) else {
            return Ok(None);
        };
        let fresh = artifact.complete
            && artifact.input_complete
            && self.digest.as_deref() == Some(artifact.input_digest.as_str());
        let gaps = transaction.rows::<ArtifactGap>(tool)?;
        let gapless = gaps.iter().all(|gap| gap.kind == "required");
        Ok((fresh && gapless).then_some(artifact))
    }

    /// Whether `tool`'s evidence was produced by this build in these
    /// surroundings, and may be reused.
    fn current_basis(&self, transaction: &Transaction<'_>, tool: &MeasureTool) -> Result<bool> {
        let bases = transaction.rows::<ArtifactBasis>(&tool.name())?;
        let [basis] = bases.as_slice() else {
            return Ok(false);
        };
        Ok(basis.reusable
            && basis.generator_build == environment::build()
            && basis.environment_digest.is_some()
            && basis.environment_digest == self.environment_digest(tool))
    }

    /// Records with `tool`'s rows, just published, what they were produced
    /// from besides the fingerprint: this build, the surroundings it read and
    /// the digests of the other tools' evidence in `reads`.
    pub(crate) fn record(
        &self,
        transaction: &Transaction<'_>,
        tool: &MeasureTool,
        reads: BTreeSet<String>,
    ) -> Result<()> {
        let name = tool.name();
        // A tool that reads its own earlier evidence is never reused.
        let mut known = !reads.contains(&name);
        let mut rows = Vec::new();
        for evidence in reads.into_iter().filter(|evidence| *evidence != name) {
            match rows_digest(transaction, &evidence)? {
                Some(rows_digest) => rows.push(EvidenceRead {
                    evidence,
                    rows_digest,
                }),
                None => known = false,
            }
        }
        let build = environment::build();
        let environment_digest = self.environment_digest(tool);
        let basis = ArtifactBasis {
            rows_digest: transaction.digest(&name).1,
            generator_build: build.to_string(),
            reusable: known
                && build != "unknown"
                && environment_digest.is_some()
                && is_static(self.config, tool),
            environment_digest,
        };
        transaction.insert_provenance(&name, &[basis])?;
        transaction.insert_provenance(&name, &rows)
    }

    fn environment_digest(&self, tool: &MeasureTool) -> Option<String> {
        let history = matches!(tool, MeasureTool::ModuleCohesion | MeasureTool::Map);
        self.environment
            .digest(tool.requires_semantic_identity(), history)
    }
}

/// Whether `tool`'s evidence is static re-analysis of the fingerprinted
/// inputs and of other tools' evidence. Tools that run the project's tests,
/// Cargo checks, rustdoc or macro expansion observe programs whose answers
/// the fingerprint does not fix, and are always produced; so is
/// `balance-risk`, which reads files its configuration names.
pub(crate) fn is_static(config: &LensConfig, tool: &MeasureTool) -> bool {
    use MeasureTool::{
        ApiHealth, ArchitectureRules, Clones, Correctness, EscapeHatches, FunctionRisk, Hotspots,
        Leverage, Locality, Map, ModuleCohesion, Reliability, TestQuality, TypeHealth,
    };
    match tool {
        Hotspots | Clones | EscapeHatches | Reliability | ArchitectureRules | ApiHealth
        | FunctionRisk | TestQuality | Correctness | Locality | Leverage | ModuleCohesion | Map => {
            true
        }
        TypeHealth => config.type_inventory == TypeInventory::Syntax,
        _ => false,
    }
}

/// Whether every evidence the tool read when it was published still has the
/// rows it read.
fn reads_current(transaction: &Transaction<'_>, tool: &str) -> Result<bool> {
    for read in transaction.rows::<EvidenceRead>(tool)? {
        if rows_digest(transaction, &read.evidence)? != Some(read.rows_digest) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The digest of `tool`'s rows as they stand in `transaction`: `Some(None)`
/// when it has none, `None` when they carry no recorded digest.
fn rows_digest(transaction: &Transaction<'_>, tool: &str) -> Result<Option<Option<String>>> {
    if transaction.replaced(tool) {
        return Ok(Some(Some(transaction.digest(tool).1)));
    }
    if !transaction.holds(tool)? {
        return Ok(Some(None));
    }
    let bases = transaction.rows::<ArtifactBasis>(tool)?;
    Ok(match bases.as_slice() {
        [basis] => Some(Some(basis.rows_digest.clone())),
        _ => None,
    })
}
