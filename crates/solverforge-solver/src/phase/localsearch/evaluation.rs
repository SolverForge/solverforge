use crate::heuristic::r#move::list_kernel::{Control, RepairBudget, RuinUndo};
use std::time::{Duration, Instant};

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::heuristic::r#move::composite::with_applied_preview;
use crate::heuristic::r#move::{Move, RuntimeCompoundMoveKind};
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, ResourceMoveCursor,
};
use crate::phase::hard_delta::{hard_score_delta, HardScoreDelta};
use crate::pinning::move_changes_pinned;
use crate::scope::{ProgressCallback, StepScope};

/// Last operation reached by a discarded trial. This separates outright
/// refusal from an applied-and-undone no-op or a scored list reversal.
#[derive(Clone, Copy)]
pub(crate) enum Discard {
    BeforeApply,
    Unchanged,
    Reversal,
}

pub(crate) enum CandidateEvaluation<Sc> {
    Interrupted { scored: bool, applied: bool },
    Scored(Sc),
    NotDoable(Discard),
    RejectedByHardImprovement(Sc),
    RejectedByScoreImprovement(Sc),
}

/// Director-only result of one trial transaction. Statistics are recorded by
/// `account_trial` on the thread that owns the step scope.
pub(crate) enum TrialOutcome<Sc> {
    Interrupted { scored: bool, applied: bool },
    NotDoable(Discard),
    Scored(Sc),
}

pub(super) fn pull_candidate<S, D, BestCb, M, C, Resources>(
    cursor: &mut C,
    resources: &mut Resources,
    scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    work: &mut impl crate::stats::choice::Observe,
) -> (Option<CandidateId>, bool)
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let (director, stop) = scope.phase_scope_mut().solver_scope_mut().trial_parts();
    let mut scan = Generation {
        work,
        stop,
        interrupted: false,
    };
    let id = cursor.pull_observed(director, resources, &mut scan);
    (id, scan.interrupted)
}

struct Generation<'a, W, F> {
    work: &'a mut W,
    stop: F,
    interrupted: bool,
}
impl<W: crate::stats::choice::Observe, F: Fn() -> bool> crate::stats::choice::Observe
    for Generation<'_, W, F>
{
    fn ledger(&mut self) -> Option<&mut crate::stats::choice::Ledger> {
        self.work.ledger()
    }
    fn stopped(&mut self) -> bool {
        self.interrupted |= (self.stop)();
        self.interrupted
    }
}

mod interval;
pub(crate) use interval::cursor_trial;

pub(super) fn trial_on_demand<S, D, BestCb, M, C, Resources>(
    mov: &MoveCandidateRef<'_, S, M>,
    scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    reference: S::Score,
) -> (
    TrialOutcome<S::Score>,
    crate::heuristic::r#move::list_kernel::RepairRecord,
)
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let solver = scope.phase_scope_mut().solver_scope_mut();
    let limit = solver.remaining_trial_scores();
    let (d, stop) = solver.trial_parts();
    let mut budget = RepairBudget::new(&stop, limit);
    let result = cursor_trial::<S, D, M, C, Resources, _>(mov, d, reference, &mut budget);
    (result, budget.record)
}

impl<Sc> TrialOutcome<Sc> {
    pub(crate) fn calculated_score(&self) -> bool {
        matches!(
            self,
            Self::Scored(_)
                | Self::NotDoable(Discard::Reversal)
                | Self::Interrupted { scored: true, .. }
        )
    }
}

/// A Cartesian trial validates the right child against the live left edit.
/// Do not apply the left twice, or poll while unwinding a partial pair.
#[cfg(test)]
#[inline]
pub(crate) fn controlled_trial<S: PlanningSolution, D: Director<S>, M: Move<S>>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
    stop: &impl Fn() -> bool,
) -> TrialOutcome<S::Score> {
    recorded_trial(
        mov,
        director,
        reference,
        |m, d, _| m.do_move(d),
        |m, d, u, _| m.undo_move(d, u),
        &mut RepairBudget::new(stop, None),
    )
}

#[inline]
pub(crate) fn recorded_trial<S: PlanningSolution, D: Director<S>, M: Move<S>, F: Fn() -> bool>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
    apply: impl Fn(&M, &mut D, &mut RepairBudget<'_, F>) -> M::Undo,
    rollback: impl FnOnce(&M, &mut D, M::Undo, &mut Option<RuinUndo>),
    budget: &mut RepairBudget<'_, F>,
) -> TrialOutcome<S::Score> {
    let MoveCandidateRef::Sequential(pair) = mov else {
        return single_trial(mov, director, reference, apply, rollback, budget);
    };
    let stop = budget.stop;
    if move_changes_pinned(mov, director) || !pair.check_side(0, director) {
        return TrialOutcome::NotDoable(Discard::BeforeApply);
    }
    if stop() {
        return TrialOutcome::Interrupted {
            scored: false,
            applied: false,
        };
    }
    let root = director.snapshot_score_state();
    let undo = pair.apply_side(0, director, |m, d| {
        (!pair.many(0) || (!budget.interrupted && budget.poll())).then(|| apply(m, d, budget))
    });
    let result = with_applied_preview(
        director,
        root,
        |d, u| pair.undo_side(0, d, u, |m, d, u| m.undo_move(d, u)),
        undo,
        |d, left| {
            if budget.interrupted || stop() {
                return TrialOutcome::Interrupted {
                    scored: false,
                    applied: true,
                };
            }
            if !pair.check_side(1, d) {
                return TrialOutcome::NotDoable(Discard::Unchanged);
            }
            let parent = d.snapshot_score_state();
            let undo = pair.apply_side(1, d, |m, d| {
                (!pair.many(1) || (!budget.interrupted && budget.poll()))
                    .then(|| apply(m, d, budget))
            });
            with_applied_preview(
                d,
                parent,
                |d, u| {
                    pair.undo_side(1, d, u, |m, d, u| {
                        rollback(m, d, u, &mut budget.record.placements)
                    })
                },
                undo,
                |d, right| {
                    if budget.interrupted || stop() {
                        return TrialOutcome::Interrupted {
                            scored: false,
                            applied: true,
                        };
                    }
                    if budget.incomplete
                        || (!pair.is_nested()
                            && pair.first().left_solution_unchanged(left)
                            && pair.second().left_solution_unchanged(right))
                    {
                        return TrialOutcome::NotDoable(Discard::Unchanged);
                    }
                    if budget.limit == Some(budget.record.scores) {
                        budget.interrupted = true;
                        return TrialOutcome::Interrupted {
                            scored: false,
                            applied: true,
                        };
                    }
                    let score = d.calculate_score();
                    if stop() {
                        return TrialOutcome::Interrupted {
                            scored: true,
                            applied: true,
                        };
                    }
                    if score == reference
                        && !pair.is_nested()
                        && pair.first().left_lists_reversed(left, d)
                        && pair.second().left_lists_reversed(right, d)
                    {
                        TrialOutcome::NotDoable(Discard::Reversal)
                    } else {
                        TrialOutcome::Scored(score)
                    }
                },
            )
        },
    );
    if !matches!(result, TrialOutcome::Interrupted { .. }) && stop() {
        TrialOutcome::Interrupted {
            scored: result.calculated_score(),
            applied: true,
        }
    } else {
        result
    }
}

/// Runs the trial transaction on `director`: the pinned/doable check, then
/// apply, score, undo and restore. A trial that left the solution unchanged
/// is not doable and is not scored. Touches nothing but the director, so it
/// can run on an evaluator replica.
#[inline]
#[cfg(test)]
pub(crate) fn run_trial<S: PlanningSolution, D: Director<S>, M: Move<S>>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference: S::Score,
) -> TrialOutcome<S::Score> {
    single_trial(
        mov,
        director,
        reference,
        |m, d, _| m.do_move(d),
        |m, d, u, _| m.undo_move(d, u),
        &mut RepairBudget::new(&|| false, None),
    )
}

#[inline]
fn single_trial<S, D, M, F: Fn() -> bool>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
    reference_score: S::Score,
    apply: impl Fn(&M, &mut D, &mut RepairBudget<'_, F>) -> M::Undo,
    rollback: impl FnOnce(&M, &mut D, M::Undo, &mut Option<RuinUndo>),
    budget: &mut RepairBudget<'_, F>,
) -> TrialOutcome<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
{
    if move_changes_pinned(mov, director) || !mov.is_doable_with_working_preview(director) {
        return TrialOutcome::NotDoable(Discard::BeforeApply);
    }

    let score_state = director.snapshot_score_state();
    let MoveCandidateRef::Borrowed(mov) = *mov else {
        unreachable!("pairs have their own preview transaction")
    };
    let undo = apply(mov, director, budget);
    let repair = budget.has_placements;
    if repair && !mov.left_solution_unchanged(&undo) && budget.limit == Some(budget.record.scores) {
        budget.interrupted = true;
    }
    let move_score = if budget.interrupted || (repair && (budget.stop)()) {
        budget.interrupted = true;
        Err(Discard::Unchanged)
    } else {
        trial_score(mov, &undo, director, reference_score)
    };
    rollback(mov, director, undo, &mut budget.record.placements);
    director.restore_score_state(score_state);
    if budget.interrupted || (repair && (budget.stop)()) {
        return TrialOutcome::Interrupted {
            applied: true,
            scored: matches!(move_score, Ok(_) | Err(Discard::Reversal)),
        };
    }
    move_score.map_or_else(TrialOutcome::NotDoable, TrialOutcome::Scored)
}

/// The score of an applied trial, or the discard stage when it is not a
/// candidate: it left the solution unchanged, or it only reversed whole
/// lists and left the score at `reference_score`, the score before the move.
#[inline]
fn trial_score<S, D, M>(
    mov: &M,
    undo: &M::Undo,
    director: &mut D,
    reference_score: S::Score,
) -> Result<S::Score, Discard>
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
{
    if mov.left_solution_unchanged(undo) {
        return Err(Discard::Unchanged);
    }
    let score = director.calculate_score();
    (score != reference_score || !mov.left_lists_reversed(undo, director))
        .then_some(score)
        .ok_or(Discard::Reversal)
}

/// Records the statistics and improvement-gate decisions for one trial
/// outcome, in the order the sequential evaluation loop has always used.
#[inline]
pub(crate) fn account_trial<S, D, ProgressCb, M>(
    mov: &MoveCandidateRef<'_, S, M>,
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
    reference_score: S::Score,
    selector_index: Option<usize>,
    elapsed: Duration,
    outcome: TrialOutcome<S::Score>,
) -> CandidateEvaluation<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
{
    if outcome.calculated_score() {
        step_scope.phase_scope_mut().record_score_calculation();
    }
    let move_score = match outcome {
        TrialOutcome::Interrupted { scored, applied } => {
            record_evaluated_elapsed(step_scope, selector_index, elapsed);
            return CandidateEvaluation::Interrupted { scored, applied };
        }
        TrialOutcome::NotDoable(reason) => {
            let move_label = mov.telemetry_label();
            record_evaluated_elapsed(step_scope, selector_index, elapsed);
            step_scope
                .phase_scope_mut()
                .record_move_kind_evaluated_unscored(move_label);
            if let Some(selector_index) = selector_index {
                step_scope
                    .phase_scope_mut()
                    .record_selector_move_not_doable(selector_index);
            } else {
                step_scope.phase_scope_mut().record_move_not_doable();
            }
            step_scope
                .phase_scope_mut()
                .record_move_kind_not_doable(move_label);
            return CandidateEvaluation::NotDoable(reason);
        }
        TrialOutcome::Scored(move_score) => move_score,
    };

    let hard_delta = hard_score_delta(reference_score, move_score);
    match hard_delta {
        Some(HardScoreDelta::Improving) => {
            step_scope.phase_scope_mut().record_move_hard_improving();
            record_conflict_repair_hard_improving(mov, step_scope);
        }
        Some(HardScoreDelta::Neutral) => {
            step_scope.phase_scope_mut().record_move_hard_neutral();
        }
        Some(HardScoreDelta::Worse) => {
            step_scope.phase_scope_mut().record_move_hard_worse();
        }
        None => {}
    }

    if mov.requires_hard_improvement() && hard_delta != Some(HardScoreDelta::Improving) {
        let move_label = mov.telemetry_label();
        record_evaluated_elapsed(step_scope, selector_index, elapsed);
        step_scope
            .phase_scope_mut()
            .record_move_kind_evaluated(move_label, move_score.compare(&reference_score));
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_move_acceptor_rejected(selector_index);
        } else {
            step_scope.phase_scope_mut().record_move_acceptor_rejected();
        }
        step_scope
            .phase_scope_mut()
            .record_move_kind_acceptor_rejected(move_label, move_score.compare(&reference_score));
        return CandidateEvaluation::RejectedByHardImprovement(move_score);
    }

    if mov.requires_score_improvement() && move_score <= reference_score {
        let move_label = mov.telemetry_label();
        record_evaluated_elapsed(step_scope, selector_index, elapsed);
        step_scope
            .phase_scope_mut()
            .record_move_kind_evaluated(move_label, move_score.compare(&reference_score));
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_move_acceptor_rejected(selector_index);
        } else {
            step_scope.phase_scope_mut().record_move_acceptor_rejected();
        }
        step_scope
            .phase_scope_mut()
            .record_move_kind_acceptor_rejected(move_label, move_score.compare(&reference_score));
        return CandidateEvaluation::RejectedByScoreImprovement(move_score);
    }

    CandidateEvaluation::Scored(move_score)
}

#[inline]
pub(crate) fn record_evaluated_move<S, D, ProgressCb>(
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
    selector_index: Option<usize>,
    evaluation_started: Instant,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    record_evaluated_elapsed(step_scope, selector_index, evaluation_started.elapsed());
}

/// Records one evaluated move whose trial time was measured elsewhere, as
/// parallel evaluation does on the evaluator that ran the trial.
#[inline]
pub(crate) fn record_evaluated_elapsed<S, D, ProgressCb>(
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
    selector_index: Option<usize>,
    elapsed: Duration,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    if let Some(selector_index) = selector_index {
        step_scope
            .phase_scope_mut()
            .record_selector_evaluated_move(selector_index, elapsed);
    } else {
        step_scope.phase_scope_mut().record_evaluated_move(elapsed);
    }
}

/// Counts a hard-improving trial of a conflict-repair candidate. Only the
/// improving branch pays for the label check.
#[inline]
fn record_conflict_repair_hard_improving<S, D, ProgressCb, M>(
    mov: &MoveCandidateRef<'_, S, M>,
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
) where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
{
    if RuntimeCompoundMoveKind::is_conflict_repair_label(mov.telemetry_label()) {
        step_scope
            .phase_scope_mut()
            .stats_mut()
            .record_conflict_repair_hard_improving();
    }
}
