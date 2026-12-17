//! The lines `verify`, `check` and `enforce` print about limits: one per
//! limit and class beyond it, what blocks first; one per reason some limits
//! could not be judged; one per softened limit; one per class whose mean
//! locality accepted shared modules raised, and one per shared module named.
use std::collections::BTreeMap;

use super::shared::Acceptance;
use super::{Evaluation, Report, Softening, Status, Strength};

impl Report {
    /// One line per exceeded limit and class (those that fail a gate
    /// first), per reason some limits could not be judged, per softened
    /// limit, per mean raised by accepted shared modules, and per shared
    /// module named.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let exceeded = self
            .evaluations
            .iter()
            .filter(|evaluation| evaluation.status == Status::Exceeded);
        let (blocking, warning): (Vec<_>, Vec<_>) =
            exceeded.partition(|evaluation| evaluation.blocking > 0);
        let mut lines = blocking
            .into_iter()
            .chain(warning)
            .map(exceeded_line)
            .collect::<Vec<_>>();
        let mut unjudged = BTreeMap::<&str, Vec<&str>>::new();
        for evaluation in &self.evaluations {
            if evaluation.status == Status::Incomplete {
                let reason = evaluation
                    .reason
                    .as_deref()
                    .unwrap_or("evidence unavailable");
                let limits = unjudged.entry(reason).or_default();
                if !limits.contains(&evaluation.limit) {
                    limits.push(evaluation.limit);
                }
            }
        }
        lines.extend(unjudged.into_iter().map(|(reason, limits)| {
            format!("limits: {} not evaluated: {reason}", limits.join(", "))
        }));
        lines.extend(
            self.softened
                .iter()
                .map(|softening| self.softened_line(softening)),
        );
        lines.extend(self.evaluations.iter().filter_map(relief_line));
        lines.extend(self.shared_modules.iter().map(Acceptance::line));
        lines
    }

    fn softened_line(&self, softening: &Softening) -> String {
        let mut than = Vec::new();
        if let (true, Some(standard)) = (
            softening.softer_than.contains(&"standard"),
            softening.standard,
        ) {
            than.push(format!("the standard {standard}"));
        }
        if let (true, Some(previous)) = (
            softening.softer_than.contains(&"previous-commit"),
            softening.previous,
        ) {
            let revision = self
                .previous_commit
                .revision
                .as_deref()
                .unwrap_or("the previous commit");
            than.push(format!("{previous} at {revision}"));
        }
        let value = softening.value.map_or_else(
            || "never failing a gate".to_string(),
            |value| value.to_string(),
        );
        format!(
            "limits: {} ({}) softened to {value}, looser than {}",
            softening.limit,
            softening.class.label(),
            than.join(" and ")
        )
    }
}

/// How an evaluation's values read: `strong, at most 20` where warning and
/// blocking coincide, otherwise where it warns and where it blocks.
fn terms(evaluation: &Evaluation) -> String {
    let bound = evaluation.bound;
    let warning = evaluation.warning_value;
    match (evaluation.strength, evaluation.blocking_value) {
        (Strength::Soft, _) => format!("soft, {} {warning}", bound.words()),
        (Strength::Strong, Some(blocking)) if blocking == warning => {
            format!("strong, {} {blocking}", bound.words())
        }
        (Strength::Strong, Some(blocking)) => format!(
            "warns {} {warning}, blocks {} {blocking}",
            bound.beyond(),
            bound.beyond()
        ),
        (Strength::Strong, None) => format!("warns {} {warning}, never blocks", bound.beyond()),
    }
}

fn exceeded_line(evaluation: &Evaluation) -> String {
    let label = evaluation.class.label();
    let head = format!(
        "limits: {} ({label}, {})",
        evaluation.limit,
        terms(evaluation)
    );
    // Where the class warns before it blocks, name how many block.
    let split = evaluation.blocking_value != Some(evaluation.warning_value);
    let blocking = match evaluation.blocking {
        count if count > 0 && split => format!(", {count} of them blocking"),
        _ => String::new(),
    };
    match evaluation.violations.as_slice() {
        [only] if evaluation.subjects == "project" => format!("{head}: {label} at {}", only.value),
        [worst, ..] => format!(
            "{head}: {} beyond it: {}{blocking}; worst {} at {}",
            evaluation.subjects,
            evaluation.violations.len(),
            worst.subject,
            worst.value
        ),
        [] => format!("{head}: exceeded"),
    }
}

/// The line about a mean that accepted shared modules raised, if any.
fn relief_line(evaluation: &Evaluation) -> Option<String> {
    let relief = evaluation.relief.as_ref()?;
    let modules = if relief.accepted == 1 {
        "module"
    } else {
        "modules"
    };
    Some(format!(
        "limits: {} ({}) judged at {} with {} shared {modules} accepted, {} points excused; measured {}",
        evaluation.limit,
        evaluation.class.label(),
        relief.judged,
        relief.accepted,
        relief.excused,
        relief.measured
    ))
}
