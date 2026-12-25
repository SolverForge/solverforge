use std::time::{Duration, Instant};

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::heuristic::r#move::{Move, RuntimeCompoundMoveKind};
use crate::heuristic::selector::move_selector::MoveCandidateRef;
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
    Scored(Sc),
    NotDoable(Discard),
    RejectedByHardImprovement(Sc),
    RejectedByScoreImprovement(Sc),
}

/// Director-only result of one trial transaction. Statistics are recorded by
/// `account_trial` on the thread that owns the step scope.
pub(crate) enum TrialOutcome<Sc> {
    NotDoable(Discard),
    Scored(Sc),
}

#[inline]
pub(crate) fn evaluate_candidate<S, D, ProgressCb, M>(
    mov: &MoveCandidateRef<'_, S, M>,
    step_scope: &mut StepScope<'_, '_, '_, S, D, ProgressCb>,
    reference_score: S::Score,
    selector_index: Option<usize>,
    evaluation_started: Instant,
) -> CandidateEvaluation<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
    M: Move<S>,
{
    if move_changes_pinned(mov, step_scope.score_director())
        || !mov.is_doable_with_working_preview(step_scope.score_director_mut())
    {
        let move_label = mov.telemetry_label();
        record_evaluated_move(step_scope, selector_index, evaluation_started);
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
        return CandidateEvaluation::NotDoable(Discard::BeforeApply);
    }

    let score_state = step_scope.score_director().snapshot_score_state();
    let undo = mov.do_move(step_scope.score_director_mut());
    let move_score = trial_score(mov, &undo, step_scope.score_director_mut(), reference_score);
    mov.undo_move(step_scope.score_director_mut(), undo);
    step_scope
        .score_director_mut()
        .restore_score_state(score_state);
    let move_score = match move_score {
        Ok(score) => score,
        Err(reason) => {
            let move_label = mov.telemetry_label();
            record_evaluated_move(step_scope, selector_index, evaluation_started);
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
    };

    step_scope.phase_scope_mut().record_score_calculation();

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
        record_evaluated_move(step_scope, selector_index, evaluation_started);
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
        record_evaluated_move(step_scope, selector_index, evaluation_started);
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

/// Runs the trial transaction on `director`: the pinned/doable check, then
/// apply, score, undo and restore. A trial that left the solution unchanged
/// is not doable and is not scored. Touches nothing but the director, so it
/// can run on an evaluator replica.
#[inline]
pub(crate) fn run_trial<S, D, M>(
    mov: &MoveCandidateRef<'_, S, M>,
    director: &mut D,
) -> TrialOutcome<S::Score>
where
    S: PlanningSolution,
    D: Director<S>,
    M: Move<S>,
{
    if move_changes_pinned(mov, director) || !mov.is_doable_with_working_preview(director) {
        return TrialOutcome::NotDoable(Discard::BeforeApply);
    }

    let reference_score = director.calculate_score();
    let score_state = director.snapshot_score_state();
    let undo = mov.do_move(director);
    let move_score = trial_score(mov, &undo, director, reference_score);
    mov.undo_move(director, undo);
    director.restore_score_state(score_state);
    move_score.map_or_else(TrialOutcome::NotDoable, TrialOutcome::Scored)
}

/// The score of an applied trial, or the discard stage when it is not a
/// candidate: it left the solution unchanged, or it only reversed whole
/// lists and left the score at `reference_score`, the score before the move.
#[inline]
fn trial_score<S, D, M>(
    mov: &MoveCandidateRef<'_, S, M>,
    undo: &<MoveCandidateRef<'_, S, M> as Move<S>>::Undo,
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
    let move_score = match outcome {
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

    step_scope.phase_scope_mut().record_score_calculation();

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
