//! Candidate generation records and in-order candidate consumption for one
//! local-search step.

use std::time::{Duration, Instant};

use crate::stats::choice::Trial;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;
use tracing::trace;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, ResourceMoveCursor,
};
use crate::phase::localsearch::evaluation::{record_evaluated_elapsed, CandidateEvaluation};
use crate::phase::localsearch::{Acceptor, ForagerDecision, LocalSearchForager};
use crate::scope::{ProgressCallback, StepScope};
use crate::stats::{CandidateTraceDisposition, CandidateTracePullToken, CandidateTraceSource};

use super::candidates::CandidateLoopState;
use super::{candidate_selector_label, take_trace_token};

pub(super) const PROGRESS_POLL_INTERVAL: u64 = 256;

/// A generated candidate waiting for its trial result.
pub(in crate::phase::localsearch) struct WindowSlot {
    pub(super) id: CandidateId,
    pub(super) selector_index: Option<usize>,
    pub(super) move_label: &'static str,
    pub(super) trace_token: Option<CandidateTracePullToken>,
}

/// Records one pulled candidate: trace pull, generation counters and
/// telemetry, and the periodic progress poll.
pub(super) fn record_generated_candidate<'a, S, D, BestCb, M, C, Resources>(
    cursor: &'a C,
    candidate_id: CandidateId,
    generation_started: Instant,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    state: &mut CandidateLoopState,
) -> (WindowSlot, MoveCandidateRef<'a, S, M>)
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let selector_index = cursor.selector_index(candidate_id);
    let mov = cursor
        .candidate(candidate_id)
        .expect("discovered candidate id must remain borrowable");
    let move_label = mov.telemetry_label();
    let trace_token = step_scope.phase_scope_mut().record_candidate_pull(
        CandidateTraceSource::LocalSearch,
        selector_index,
        candidate_id.index(),
        None,
        &mov,
    );
    let generation_elapsed = generation_started.elapsed();
    state.generated_moves += 1;
    step_scope
        .phase_scope_mut()
        .record_move_kind_generated(move_label);
    if let Some(selector_index) = selector_index {
        step_scope
            .phase_scope_mut()
            .record_selector_generated_move_lazy(
                selector_index,
                || candidate_selector_label(&mov),
                generation_elapsed,
            );
    } else {
        step_scope
            .phase_scope_mut()
            .record_generated_move(generation_elapsed);
    }
    if step_scope.progress_polling_required()
        && state.generated_moves.is_multiple_of(PROGRESS_POLL_INTERVAL)
    {
        step_scope.phase_scope_mut().report_progress_if_due();
    }
    (
        WindowSlot {
            id: candidate_id,
            selector_index,
            move_label,
            trace_token,
        },
        mov,
    )
}

/// Feeds one trial result through accounting, the acceptor and the forager,
/// and returns the ID to release after the candidate borrow ends.
#[allow(clippy::too_many_arguments)]
pub(super) fn consume_candidate<S, D, BestCb, M, A, Fo>(
    mov: MoveCandidateRef<'_, S, M>,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    slot: &WindowSlot,
    evaluate: impl FnOnce(
        &MoveCandidateRef<'_, S, M>,
        &mut StepScope<'_, '_, '_, S, D, BestCb>,
    ) -> (
        CandidateEvaluation<S::Score>,
        crate::heuristic::r#move::list_kernel::RepairRecord,
    ),
    elapsed: impl FnOnce() -> Duration,
    trial_accounted: bool,
    last_step_score: S::Score,
    acceptor: &mut A,
    forager: &mut Fo,
    requires_move_signatures: bool,
    state: &mut CandidateLoopState,
    work: &mut impl crate::stats::choice::Observe,
    index: usize,
) -> Option<CandidateId>
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    A: Acceptor<S>,
    Fo: LocalSearchForager<S, M>,
{
    let candidate_id = slot.id;
    let selector_index = slot.selector_index;
    let move_label = slot.move_label;
    let trace_token = slot.trace_token;
    state.evaluated_moves += 1;

    let (evaluation, record) = evaluate(&mov, step_scope);
    if let (Some(token), Some(end)) = (trace_token, record.scalar_end) {
        step_scope
            .phase_scope_mut()
            .solver_scope_mut()
            .resolve_interval_trace(token, end);
    }
    step_scope
        .phase_scope_mut()
        .solver_scope_mut()
        .record_inner_scores(record.scores);
    if let (false, Some(w)) = (trial_accounted, work.ledger()) {
        let reason = match &evaluation {
            CandidateEvaluation::NotDoable(reason) => Some(*reason),
            CandidateEvaluation::Interrupted { scored, applied } => {
                interrupted_work(*scored, *applied)
            }
            _ => None,
        };
        account_work(w, index, &mov, &record, reason);
    }
    let move_score = match evaluation {
        CandidateEvaluation::Interrupted { .. } => {
            state.interrupted = true;
            if let Some(w) = work.ledger() {
                w.consume(index, Trial::Unscored);
            }
            if let Some(token) = trace_token {
                step_scope
                    .phase_scope_mut()
                    .record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::InterruptedBeforeEvaluation,
                    );
            }
            return Some(candidate_id);
        }
        CandidateEvaluation::Scored(score) => {
            if let Some(token) = trace_token {
                step_scope
                    .phase_scope_mut()
                    .record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::Evaluated,
                    );
            }
            step_scope
                .phase_scope_mut()
                .record_move_kind_evaluated(move_label, score.compare(&last_step_score));
            score
        }
        CandidateEvaluation::NotDoable(_) => {
            if let Some(w) = work.ledger() {
                w.consume(index, Trial::NotDoable);
            }
            record_rejected_trace(
                step_scope,
                trace_token,
                CandidateTraceDisposition::NotDoable,
            );
            return Some(candidate_id);
        }
        CandidateEvaluation::RejectedByHardImprovement(_) => {
            if let Some(w) = work.ledger() {
                w.consume(index, Trial::Reject);
            }
            record_rejected_trace(
                step_scope,
                trace_token,
                CandidateTraceDisposition::RejectedByHardImprovement,
            );
            return Some(candidate_id);
        }
        CandidateEvaluation::RejectedByScoreImprovement(_) => {
            if let Some(w) = work.ledger() {
                w.consume(index, Trial::Reject);
            }
            record_rejected_trace(
                step_scope,
                trace_token,
                CandidateTraceDisposition::RejectedByScoreImprovement,
            );
            return Some(candidate_id);
        }
    };
    // Moves that own a prebuilt signature lend it; dynamic builders produce
    // one that lives for this decision alone.
    let move_signature =
        requires_move_signatures.then(|| mov.tabu_signature(step_scope.score_director()));

    let accepted = acceptor.is_accepted(&last_step_score, &move_score, move_signature.as_deref());

    record_evaluated_elapsed(step_scope, selector_index, elapsed());
    if let (false, Some(w)) = (accepted, work.ledger()) {
        w.consume(index, Trial::Reject);
    }
    if accepted {
        step_scope
            .phase_scope_mut()
            .record_move_kind_accepted(move_label);
        state.accepted_labels.record(move_label);
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_move_accepted(selector_index);
        } else {
            step_scope.phase_scope_mut().record_move_accepted();
        }
        state.accepted_moves += 1;
    } else {
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::AcceptorRejected,
                );
        }
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_move_acceptor_rejected(selector_index);
        } else {
            step_scope.phase_scope_mut().record_move_acceptor_rejected();
        }
        step_scope
            .phase_scope_mut()
            .record_move_kind_acceptor_rejected(move_label, move_score.compare(&last_step_score));
    }

    trace!(
        event = "step",
        step = step_scope.step_index(),
        move_index = candidate_id.index(),
        score = %move_score,
        accepted = accepted,
    );

    if accepted {
        let decision = forager.add_move_index(candidate_id, move_score);
        if decision != ForagerDecision::Release {
            state.repair = (record.placements.is_some() || record.scalar_end.is_some())
                .then_some((candidate_id, record));
        }
        match decision {
            ForagerDecision::Keep => {
                if let Some(w) = work.ledger() {
                    w.consume(index, Trial::Retain(candidate_id.index()));
                }
                if let Some(token) = trace_token {
                    state.accepted_trace_tokens.push((candidate_id, token));
                }
                None
            }
            ForagerDecision::Release => {
                if let Some(w) = work.ledger() {
                    w.consume(index, Trial::Accepted);
                }
                if let Some(token) = trace_token {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                }
                Some(candidate_id)
            }
            ForagerDecision::Replace(replaced_id) => {
                if let Some(w) = work.ledger() {
                    w.consume(index, Trial::Retain(candidate_id.index()));
                }
                if let Some(token) = take_trace_token(&mut state.accepted_trace_tokens, replaced_id)
                {
                    step_scope
                        .phase_scope_mut()
                        .record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                }
                if let Some(token) = trace_token {
                    state.accepted_trace_tokens.push((candidate_id, token));
                }
                Some(replaced_id)
            }
        }
    } else {
        Some(candidate_id)
    }
}

/// Ends the window at `index` because of an interruption: slot `index` gets
/// the sequential loop's `InterruptedBeforeEvaluation` record and stays live,
/// exactly as the sequential loop leaves it; later slots are discarded.
/// `evaluated` tells whether the window's trials already ran.
pub(super) fn interrupt_window_at<S, D, BestCb, M, C, Resources>(
    cursor: &mut C,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    window: &[WindowSlot],
    index: usize,
    evaluated: usize,
) where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    let slot = &window[index];
    if let Some(token) = slot.trace_token {
        step_scope
            .phase_scope_mut()
            .record_candidate_trace_disposition(
                token,
                CandidateTraceDisposition::InterruptedBeforeEvaluation,
            );
    }
    if index < evaluated {
        step_scope.phase_scope_mut().record_move_speculative();
    }
    discard_window_from(cursor, step_scope, window, index + 1, evaluated);
}

/// Discards slots `from..` of a window that the step will not consume:
/// records `DiscardedSpeculative`, releases them, and counts them as
/// speculative work when their trials already ran.
pub(super) fn discard_window_from<S, D, BestCb, M, C, Resources>(
    cursor: &mut C,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    window: &[WindowSlot],
    from: usize,
    evaluated: usize,
) where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
{
    for (index, slot) in window.iter().enumerate().skip(from) {
        if let Some(token) = slot.trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::DiscardedSpeculative,
                );
        }
        if index < evaluated {
            step_scope.phase_scope_mut().record_move_speculative();
        }
        assert!(cursor.release_candidate(slot.id));
    }
}

fn record_rejected_trace<S, D, BestCb>(
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    trace_token: Option<CandidateTracePullToken>,
    disposition: CandidateTraceDisposition,
) where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    if let Some(token) = trace_token {
        let phase_scope = step_scope.phase_scope_mut();
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
        phase_scope.record_candidate_trace_disposition(token, disposition);
    }
}
pub(super) fn account_work<S: PlanningSolution, M: Move<S>>(
    ledger: &mut crate::stats::choice::Ledger,
    index: usize,
    mov: &MoveCandidateRef<'_, S, M>,
    record: &crate::heuristic::r#move::list_kernel::RepairRecord,
    reason: Option<crate::phase::localsearch::evaluation::Discard>,
) {
    use crate::phase::localsearch::evaluation::Discard;
    ledger.repair(index, record.edits, record.scores);
    if matches!(reason, Some(Discard::BeforeApply)) {
        return;
    }
    let mut endpoints = 0;
    let scored = !matches!(reason, Some(Discard::Unchanged));
    if scored {
        // The cursor still owns the full interval. Attribute only the chosen
        // prefix, or the rows actually tried if interrupted before selection.
        if let Some(end) = record.scalar_end {
            endpoints = end as u128;
        } else if record.scalar_scored {
            endpoints = u128::from(record.edits);
        } else {
            mov.for_each_affected_entity(&mut |_| endpoints += 1);
        }
    }
    ledger.trial(index, endpoints, scored);
}
pub(super) fn interrupted_work(
    scored: bool,
    applied: bool,
) -> Option<crate::phase::localsearch::evaluation::Discard> {
    use crate::phase::localsearch::evaluation::Discard;
    if !applied {
        Some(Discard::BeforeApply)
    } else if !scored {
        Some(Discard::Unchanged)
    } else {
        None
    }
}
