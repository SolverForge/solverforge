//! Telemetry snapshots of solve-wide statistics.

use std::borrow::Cow;

use super::super::{CandidateTraceTelemetry, PhaseStats, PhaseTelemetry, SolverTelemetry};
use super::SolverStats;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(super) struct FinishedPhase {
    stats: PhaseStats,
    elapsed: std::time::Duration,
    score_improving: u64,
    applied_improving: u64,
}

impl FinishedPhase {
    pub(super) fn fold(
        mut stats: PhaseStats,
        elapsed: std::time::Duration,
        totals: &mut PhaseStats,
    ) -> Self {
        let score_improving = stats.moves_score_improving();
        let applied_improving = stats.moves_applied_improving();
        totals.fold_finished(&mut stats);
        Self {
            stats,
            elapsed,
            score_improving,
            applied_improving,
        }
    }
}

impl SolverStats {
    /// Returns the solve's telemetry: run totals, one entry per started phase
    /// (the running one last), and the applied-move and candidate traces.
    pub fn snapshot(&self) -> SolverTelemetry {
        self.snapshot_with_applied_move_trace(true)
    }

    /// Returns the solve's telemetry without the applied-move trace and without
    /// the candidate trace.
    pub fn snapshot_without_applied_move_trace(&self) -> SolverTelemetry {
        self.snapshot_with_applied_move_trace(false)
    }

    /// Ends the statistics and returns what [`Self::snapshot`] would, handing
    /// over the recorded entries instead of copying them.
    pub(crate) fn into_snapshot(mut self) -> SolverTelemetry {
        self.end_phase();
        let mut telemetry = self.counter_telemetry(&self.folded);
        // The trace header keeps its own plan, so only a solve without a trace
        // can hand its plan over.
        telemetry.resolved_phase_plan = match self.resolved_phase_plan.take() {
            Some(plan) => Some(*plan),
            None => self.terminal_plan().cloned(),
        };
        telemetry.candidate_trace = self
            .candidate_trace
            .take()
            .map(|trace| trace.into_snapshot());
        (
            telemetry.selector_telemetry,
            telemetry.move_telemetry,
            telemetry.applied_move_trace,
        ) = self.folded.into_breakdowns();
        telemetry
    }

    fn snapshot_totals(&self, include_applied_move_trace: bool) -> Cow<'_, PhaseStats> {
        match self.phase() {
            Some(phase) => Cow::Owned(self.folded.merged(phase, include_applied_move_trace)),
            None => Cow::Borrowed(&self.folded),
        }
    }

    fn snapshot_with_applied_move_trace(
        &self,
        include_applied_move_trace: bool,
    ) -> SolverTelemetry {
        let totals = self.snapshot_totals(include_applied_move_trace);
        let mut telemetry = self.counter_telemetry(&totals);
        telemetry.resolved_phase_plan = self.terminal_plan().cloned();
        if include_applied_move_trace {
            telemetry.candidate_trace = self
                .candidate_trace
                .as_deref()
                .map(CandidateTraceTelemetry::snapshot);
        }
        match totals {
            Cow::Owned(totals) => {
                (
                    telemetry.selector_telemetry,
                    telemetry.move_telemetry,
                    telemetry.applied_move_trace,
                ) = totals.into_breakdowns();
            }
            Cow::Borrowed(totals) => {
                telemetry.selector_telemetry = totals.selector_telemetry().to_vec();
                telemetry.move_telemetry = totals.move_telemetry();
                if include_applied_move_trace {
                    telemetry.applied_move_trace = totals.applied_move_trace().to_vec();
                }
            }
        }
        telemetry
    }

    /// The counters of `totals` and one entry per started phase; breakdowns,
    /// traces and the phase plan are left empty.
    fn counter_telemetry(&self, totals: &PhaseStats) -> SolverTelemetry {
        let mut phases = Vec::<PhaseTelemetry>::with_capacity(
            self.finished_phases.len() + usize::from(self.current_phase.is_some()),
        );
        phases.extend(self.finished_phases.iter().map(|phase| PhaseTelemetry {
            moves_score_improving: phase.score_improving,
            moves_applied_improving: phase.applied_improving,
            ..phase.stats.snapshot_with_elapsed(phase.elapsed)
        }));
        if let Some(phase) = &self.current_phase {
            phases.push(
                phase
                    .stats
                    .snapshot_with_elapsed(self.running_elapsed(phase)),
            );
        }
        SolverTelemetry {
            elapsed: self.elapsed(),
            step_count: totals.step_count,
            moves_generated: totals.moves_generated,
            moves_evaluated: totals.moves_evaluated,
            moves_speculative: totals.moves_speculative,
            moves_accepted: totals.moves_accepted,
            moves_applied: totals.moves_applied,
            moves_score_improving: totals.moves_score_improving(),
            moves_applied_improving: totals.moves_applied_improving(),
            moves_not_doable: totals.moves_not_doable,
            moves_acceptor_rejected: totals.moves_acceptor_rejected,
            moves_forager_ignored: totals.moves_forager_ignored,
            moves_hard_improving: totals.moves_hard_improving,
            moves_hard_neutral: totals.moves_hard_neutral,
            moves_hard_worse: totals.moves_hard_worse,
            conflict_repair_provider_generated: totals.conflict_repair_provider_generated,
            conflict_repair_duplicate_filtered: totals.conflict_repair_duplicate_filtered,
            conflict_repair_illegal_filtered: totals.conflict_repair_illegal_filtered,
            conflict_repair_not_doable_filtered: totals.conflict_repair_not_doable_filtered,
            conflict_repair_hard_improving: totals.conflict_repair_hard_improving,
            conflict_repair_exposed: totals.conflict_repair_exposed,
            score_calculations: totals.score_calculations,
            construction_slots_assigned: totals.construction_slots_assigned,
            construction_slots_kept: totals.construction_slots_kept,
            construction_slots_no_doable: totals.construction_slots_no_doable,
            scalar_assignment_required_remaining: self.scalar_assignment_required_remaining(),
            problem_changes_applied: self.problem_changes_applied,
            generation_time: totals.generation_time(),
            evaluation_time: totals.evaluation_time(),
            phases,
            selector_telemetry: Vec::new(),
            move_telemetry: Vec::new(),
            applied_move_trace: Vec::new(),
            candidate_trace: None,
            resolved_phase_plan: None,
        }
    }
}
