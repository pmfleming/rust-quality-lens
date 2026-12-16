//! Published coverage, shared by the map, correctness, function risk and review.
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use super::{InputState, InputStatus};
use crate::schema::{ArtifactInput, CoverageLine, CoverageMetric, LINE_MODEL, ReviewRun};
use crate::store::Transaction;
use crate::util::round2;

pub(crate) fn state(evidence: &Transaction<'_>, fingerprint: &Value) -> InputState {
    super::state_in(
        evidence,
        "coverage",
        fingerprint["digest"].as_str().unwrap_or_default(),
    )
}

pub(crate) fn file_metrics(evidence: &Transaction<'_>) -> Result<Vec<CoverageMetric>> {
    let mut rows = evidence.rows::<CoverageMetric>("coverage")?;
    rows.retain(|row| row.path.is_some() && row.metric == "lines");
    Ok(rows)
}

pub(crate) struct Lines {
    pub(crate) state: InputState,
    hits: BTreeMap<String, BTreeMap<u64, bool>>,
}

impl Lines {
    pub(crate) fn load(evidence: &Transaction<'_>, fingerprint: &Value) -> Result<Self> {
        let mut state = state(evidence, fingerprint);
        let mut hits = BTreeMap::<String, BTreeMap<u64, bool>>::new();
        if state.status == InputStatus::Available {
            let current_model =
                evidence
                    .rows::<ArtifactInput>("coverage")?
                    .into_iter()
                    .any(|input| {
                        input.name == "line_model" && input.text.as_deref() == Some(LINE_MODEL)
                    });
            if current_model {
                for row in evidence.rows::<CoverageLine>("coverage")? {
                    hits.entry(row.path)
                        .or_default()
                        .insert(row.line, row.covered);
                }
            } else {
                state = InputState::new(
                    InputStatus::Stale,
                    Some("coverage line model changed; rerun measurement".into()),
                );
            }
        }
        Ok(Self { state, hits })
    }

    /// Executable and covered lines of `path` in `range`, except those in
    /// any of `except`.
    pub(crate) fn count(
        &self,
        path: &str,
        range: RangeInclusive<u64>,
        except: &[RangeInclusive<u64>],
    ) -> (u64, u64) {
        self.hits.get(path).map_or((0, 0), |hits| {
            count_hits(
                hits.range(range)
                    .filter(|(line, _)| !except.iter().any(|lines| lines.contains(line)))
                    .map(|(_, covered)| *covered),
            )
        })
    }

    fn count_changes(&self, ranges: &BTreeMap<String, Vec<[u64; 2]>>) -> (u64, u64) {
        count_hits(ranges.iter().flat_map(|(path, ranges)| {
            self.hits
                .get(path)
                .into_iter()
                .flatten()
                .filter_map(|(line, covered)| {
                    ranges
                        .iter()
                        .any(|[start, end]| (start..=end).contains(&line))
                        .then_some(*covered)
                })
        }))
    }
}

fn count_hits(hits: impl Iterator<Item = bool>) -> (u64, u64) {
    hits.fold((0, 0), |(total, covered), hit| {
        (total + 1, covered + u64::from(hit))
    })
}

pub(crate) fn changed_coverage(
    run: &mut ReviewRun,
    transaction: &Transaction<'_>,
    ranges: &BTreeMap<String, Vec<[u64; 2]>>,
    fingerprint: &Value,
) {
    let Ok(coverage) = Lines::load(transaction, fingerprint) else {
        run.coverage_status = "unavailable".into();
        run.coverage_reason = Some("coverage evidence is unreadable".into());
        return;
    };
    let status = match coverage.state.status {
        InputStatus::Available => {
            let (executable, covered) = coverage.count_changes(ranges);
            run.changed_executable_lines = Some(executable);
            run.changed_covered_lines = Some(covered);
            run.changed_line_coverage_percent =
                (executable > 0).then(|| round2(covered as f64 / executable as f64 * 100.0));
            "observed"
        }
        InputStatus::Stale => "stale",
        InputStatus::Missing => "unavailable",
        InputStatus::Partial => "partial",
    };
    run.coverage_status = status.into();
    run.coverage_reason = coverage.state.reason;
}
