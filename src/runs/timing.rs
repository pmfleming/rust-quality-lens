//! A run's phases and child commands, and where its time went: the spans
//! they, and the tools `measure` produced, covered.
use anyhow::Result;
use std::collections::BTreeMap;
use std::time::Instant;

use super::schema::{RunCommand, RunPhase};
use super::store::RunStore;

/// A finished phase or child process, numbered and keyed when written.
pub(super) enum Step {
    Phase(RunPhase),
    Command(RunCommand),
}

impl Step {
    /// When it started, after the run did, and how long it took.
    fn span(&self) -> (Option<i64>, i64) {
        match self {
            Self::Phase(phase) => (phase.started_ms, phase.duration_ms),
            Self::Command(command) => (command.started_ms, command.duration_ms),
        }
    }

    fn write(
        self,
        store: &RunStore,
        run_id: String,
        ordinal: i64,
        tool: Option<String>,
    ) -> Result<()> {
        match self {
            Self::Phase(phase) => store.upsert(
                &[RunPhase {
                    run_id,
                    ordinal,
                    tool,
                    ..phase
                }],
                &[],
            ),
            Self::Command(command) => store.upsert(
                &[RunCommand {
                    run_id,
                    ordinal,
                    tool,
                    ..command
                }],
                &[],
            ),
        }
    }
}

/// One run's steps so far, the spans they covered and its summed phases;
/// kept by the recorder thread.
#[derive(Default)]
pub(super) struct Timing {
    /// Phases and commands written so far.
    steps: i64,
    /// Start and end, in milliseconds after the run started.
    spans: Vec<(i64, i64)>,
    /// Count and total milliseconds per summed phase and tool.
    summed: BTreeMap<(&'static str, Option<String>), (i64, i64)>,
}

impl Timing {
    /// Writes one phase or command of `tool`, numbered in the order they
    /// ended, and notes its span.
    pub(super) fn step(
        &mut self,
        store: &RunStore,
        run_id: &str,
        step: Step,
        tool: Option<String>,
    ) -> Result<()> {
        let (started_ms, duration_ms) = step.span();
        self.cover(started_ms, duration_ms);
        self.steps += 1;
        step.write(store, run_id.into(), self.steps, tool)
    }

    /// Notes a span that started `started_ms` after the run did, when known.
    pub(super) fn cover(&mut self, started_ms: Option<i64>, duration_ms: i64) {
        if let Some(start) = started_ms {
            self.spans.push((start, start.saturating_add(duration_ms)));
        }
    }

    /// Adds one short step to the summed phase `name` of `tool`.
    pub(super) fn add(
        &mut self,
        name: &'static str,
        tool: Option<String>,
        started_ms: Option<i64>,
        duration_ms: i64,
    ) {
        self.cover(started_ms, duration_ms);
        let (count, total) = self.summed.entry((name, tool)).or_default();
        *count += 1;
        *total += duration_ms;
    }

    /// Writes the summed phases and `history-write`, the wait at exit for
    /// this record since `finishing` (it follows the run's `duration_ms`).
    /// Returns the milliseconds of the run that no step covered.
    pub(super) fn finish(
        &mut self,
        store: &RunStore,
        run_id: &str,
        duration_ms: i64,
        finishing: Instant,
    ) -> Result<i64> {
        for (tool, phase) in self.take_summed() {
            self.step(store, run_id, Step::Phase(phase), tool)?;
        }
        let writing = RunPhase {
            name: "history-write".into(),
            duration_ms: i64::try_from(finishing.elapsed().as_millis()).unwrap_or(i64::MAX),
            started_ms: Some(duration_ms),
            ..RunPhase::default()
        };
        self.step(store, run_id, Step::Phase(writing), None)?;
        Ok(self.uncovered(duration_ms))
    }

    /// The summed phases as rows with their tool, emptying them. The detail
    /// counts the steps; they have no single start.
    fn take_summed(&mut self) -> Vec<(Option<String>, RunPhase)> {
        std::mem::take(&mut self.summed)
            .into_iter()
            .map(|((name, tool), (count, total))| {
                let phase = RunPhase {
                    name: name.into(),
                    duration_ms: total,
                    detail: Some(format!("{count} steps")),
                    ..RunPhase::default()
                };
                (tool, phase)
            })
            .collect()
    }

    /// Milliseconds of the first `duration_ms` of the run that no span covers.
    fn uncovered(&self, duration_ms: i64) -> i64 {
        let mut spans = self
            .spans
            .iter()
            .map(|(start, end)| ((*start).clamp(0, duration_ms), (*end).clamp(0, duration_ms)))
            .filter(|(start, end)| start < end)
            .collect::<Vec<_>>();
        spans.sort_unstable();
        let mut covered = 0;
        let mut reached = 0;
        for (start, end) in spans {
            covered += end - start.max(reached).min(end);
            reached = reached.max(end);
        }
        duration_ms.max(0) - covered
    }
}

#[cfg(test)]
mod tests {
    use super::Timing;

    #[test]
    fn overlapping_and_nested_spans_count_once() {
        let mut timing = Timing::default();
        // A tool, a phase inside it, two parallel commands and one span
        // that runs past the end of the run.
        timing.cover(Some(10), 40);
        timing.cover(Some(20), 10);
        timing.cover(Some(60), 20);
        timing.cover(Some(70), 20);
        timing.cover(Some(95), 50);
        timing.cover(None, 1_000);
        assert_eq!(timing.uncovered(100), 100 - 40 - 30 - 5);
        assert_eq!(Timing::default().uncovered(7), 7);
    }

    #[test]
    fn summed_steps_become_one_phase_per_tool() {
        let mut timing = Timing::default();
        timing.add("evidence-read", None, Some(0), 3);
        timing.add("evidence-read", None, Some(5), 4);
        timing.add("evidence-read", Some("map".into()), Some(20), 1);
        assert_eq!(timing.uncovered(30), 30 - 8);
        let phases = timing.take_summed();
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[0].0, None);
        assert_eq!(phases[0].1.duration_ms, 7);
        assert_eq!(phases[0].1.detail.as_deref(), Some("2 steps"));
        assert_eq!(phases[0].1.started_ms, None);
        assert_eq!(phases[1].0.as_deref(), Some("map"));
        assert!(timing.take_summed().is_empty());
    }
}
