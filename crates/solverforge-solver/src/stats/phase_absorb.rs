//! Folding one phase's statistics into an accumulator.
//!
//! Run totals are the fold of every finished phase into one accumulator, so a
//! counter recorded once per phase can never disagree with its run total.

use super::{PhaseStats, APPLIED_MOVE_TRACE_LIMIT};
use crate::stats::{AppliedMoveTelemetry, MoveTelemetry, SelectorTelemetry};

impl PhaseStats {
    /// Move the finished phase's breakdowns into the run. Only the two
    /// improvement counts derived from move kinds are needed by its summary.
    pub(crate) fn fold_finished(&mut self, other: &mut PhaseStats) {
        self.absorb_counters(other);
        let selectors = std::mem::take(&mut other.selector_stats);
        if self.selector_stats.is_empty() {
            self.selector_stats = selectors;
        } else {
            for mut selector in selectors {
                let label = std::mem::take(&mut selector.selector_label);
                let entry = self.selector_stats_entry_with_label(selector.selector_index, label);
                add_selector(entry, &selector);
            }
        }
        let moves = std::mem::take(&mut other.move_stats);
        if self.move_stats.is_empty() {
            self.move_stats = moves;
        } else {
            for (label, entry) in moves {
                self.move_stats
                    .entry(label)
                    .and_modify(|total| add_move(total, &entry))
                    .or_insert(entry);
            }
        }
        let trace = std::mem::take(&mut other.applied_move_trace);
        if self.applied_move_trace.is_empty() {
            self.applied_move_trace = trace;
        } else {
            let room = APPLIED_MOVE_TRACE_LIMIT - self.applied_move_trace.len();
            self.applied_move_trace.extend(trace.into_iter().take(room));
        }
    }

    /// Returns `self` plus `other` as one owned record. The applied-move trace
    /// stays empty unless the caller publishes it.
    pub(crate) fn merged(&self, other: &PhaseStats, include_trace: bool) -> PhaseStats {
        let mut totals = PhaseStats {
            selector_stats: self.selector_stats.clone(),
            move_stats: self.move_stats.clone(),
            applied_move_trace: Vec::new(),
            ..*self
        };
        totals.absorb_counters(other);
        for selector in &other.selector_stats {
            let entry = totals.selector_stats_entry_lazy(
                selector.selector_index,
                !selector.selector_label.starts_with("selector-"),
                || selector.selector_label.clone(),
            );
            add_selector(entry, selector);
        }
        for (label, entry) in &other.move_stats {
            add_move(totals.move_stats_entry(label), entry);
        }
        if include_trace {
            totals.applied_move_trace.extend(
                self.applied_move_trace
                    .iter()
                    .chain(&other.applied_move_trace)
                    .take(APPLIED_MOVE_TRACE_LIMIT)
                    .copied(),
            );
        }
        totals
    }

    /// Gives up the record's selector entries, move-kind entries and
    /// applied-move trace, in publication order.
    pub(crate) fn into_breakdowns(
        self,
    ) -> (
        Vec<SelectorTelemetry>,
        Vec<MoveTelemetry>,
        Vec<AppliedMoveTelemetry>,
    ) {
        (
            self.selector_stats,
            self.move_stats.into_values().collect(),
            self.applied_move_trace,
        )
    }

    fn absorb_counters(&mut self, other: &PhaseStats) {
        self.step_count += other.step_count;
        self.moves_generated += other.moves_generated;
        self.moves_evaluated += other.moves_evaluated;
        self.moves_speculative += other.moves_speculative;
        self.moves_accepted += other.moves_accepted;
        self.moves_applied += other.moves_applied;
        self.moves_not_doable += other.moves_not_doable;
        self.moves_acceptor_rejected += other.moves_acceptor_rejected;
        self.moves_forager_ignored += other.moves_forager_ignored;
        self.moves_hard_improving += other.moves_hard_improving;
        self.moves_hard_neutral += other.moves_hard_neutral;
        self.moves_hard_worse += other.moves_hard_worse;
        self.conflict_repair_provider_generated += other.conflict_repair_provider_generated;
        self.conflict_repair_duplicate_filtered += other.conflict_repair_duplicate_filtered;
        self.conflict_repair_illegal_filtered += other.conflict_repair_illegal_filtered;
        self.conflict_repair_not_doable_filtered += other.conflict_repair_not_doable_filtered;
        self.conflict_repair_hard_improving += other.conflict_repair_hard_improving;
        self.conflict_repair_exposed += other.conflict_repair_exposed;
        self.score_calculations += other.score_calculations;
        self.construction_slots_assigned += other.construction_slots_assigned;
        self.construction_slots_kept += other.construction_slots_kept;
        self.construction_slots_no_doable += other.construction_slots_no_doable;
        self.scalar_assignment_required_remaining = other.scalar_assignment_required_remaining;
        self.generation_time += other.generation_time;
        self.evaluation_time += other.evaluation_time;
    }
}

fn add_selector(into: &mut SelectorTelemetry, from: &SelectorTelemetry) {
    into.moves_generated += from.moves_generated;
    into.moves_evaluated += from.moves_evaluated;
    into.moves_accepted += from.moves_accepted;
    into.moves_applied += from.moves_applied;
    into.moves_not_doable += from.moves_not_doable;
    into.moves_acceptor_rejected += from.moves_acceptor_rejected;
    into.moves_forager_ignored += from.moves_forager_ignored;
    into.moves_hard_improving += from.moves_hard_improving;
    into.moves_hard_neutral += from.moves_hard_neutral;
    into.moves_hard_worse += from.moves_hard_worse;
    into.generation_time += from.generation_time;
    into.evaluation_time += from.evaluation_time;
}

fn add_move(into: &mut MoveTelemetry, from: &MoveTelemetry) {
    into.moves_generated += from.moves_generated;
    into.moves_evaluated += from.moves_evaluated;
    into.moves_accepted += from.moves_accepted;
    into.moves_applied += from.moves_applied;
    into.moves_not_doable += from.moves_not_doable;
    into.moves_acceptor_rejected += from.moves_acceptor_rejected;
    into.moves_forager_ignored += from.moves_forager_ignored;
    into.moves_score_improving += from.moves_score_improving;
    into.moves_applied_improving += from.moves_applied_improving;
    into.moves_score_equal += from.moves_score_equal;
    into.moves_score_worse += from.moves_score_worse;
    into.moves_rejected_improving += from.moves_rejected_improving;
    into.applied_score_improvement += from.applied_score_improvement;
}
