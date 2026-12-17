//! Limit results in run history: one row per limit and class of code.
use super::{Report, Status};
use crate::config::LensConfig;
use crate::runs::RunLimit;

pub(super) fn record(config: &LensConfig, report: &Report) {
    let rows = report.evaluations.iter().map(|evaluation| RunLimit {
        limit_id: evaluation.limit.into(),
        class: evaluation.class.as_str().into(),
        status: match evaluation.status {
            Status::Passed => "passed",
            Status::Exceeded => "exceeded",
            Status::Incomplete => "incomplete",
        }
        .into(),
        warning_value: evaluation.warning_value,
        blocking_value: evaluation.blocking_value,
        observed: evaluation.observed,
        exceeded: i64::try_from(evaluation.violations.len()).unwrap_or(i64::MAX),
        blocking: i64::try_from(evaluation.blocking).unwrap_or(i64::MAX),
        worst: evaluation.violations.first().map(|row| row.subject.clone()),
        measured: evaluation.relief.as_ref().map(|relief| relief.measured),
        shared_modules: evaluation
            .relief
            .as_ref()
            .map(|relief| i64::try_from(relief.accepted).unwrap_or(i64::MAX)),
        excused: evaluation.relief.as_ref().map(|relief| relief.excused),
        ..RunLimit::default()
    });
    crate::runs::limit_results(config, rows.collect());
}
