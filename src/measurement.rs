pub(crate) mod field;
mod output;
pub(crate) use output::{
    Produced, Publication, Rows, publish, publish_in, publish_now, publish_recorded, status,
};
mod reuse;
pub(crate) use reuse::{Reuse, is_static};
mod confidence;
mod paths;
mod snapshot;
pub(crate) use snapshot::InputSnapshot;

pub(crate) use confidence::{
    MeasurementConfidence, evidence_confidence, source_confidence_from_inventory,
    source_scan_confidence_with_errors,
};
pub(crate) use paths::{
    RULESET_ID, RULESET_VERSION, classify_module, classify_path, module_for_path,
    test_kind_for_path, title_from_name,
};

pub(crate) const MODEL_ID: &str = "rqlens.architecture_risk";
pub(crate) const MODEL_VERSION: u64 = 4;

/// Empirical ceiling-rank percentile; callers choose their output rounding.
pub(crate) fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    let last = sorted.len().saturating_sub(1);
    let index = ((last as f64 * quantile).ceil() as usize).min(last);
    sorted.get(index).copied().unwrap_or_default()
}
