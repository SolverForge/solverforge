//! The one-evaluator candidate loop: pull, check, trial and decide one
//! candidate at a time on the main director.

use crate::stats::choice::Trial;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::ResourceMoveCursor;
use crate::phase::control::{
    should_interrupt_before_candidate, should_interrupt_before_evaluation, CONTROL_POLL_INTERVAL,
};
use crate::phase::localsearch::evaluation::{account_trial, recorded_trial};
use crate::phase::localsearch::{Acceptor, LocalSearchForager};
use crate::scope::{ProgressCallback, StepScope};
use crate::stats::CandidateTraceDisposition;

use super::candidates::CandidateLoopState;
use super::decision::{consume_candidate, record_generated_candidate};

#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_candidates<S, D, BestCb, M, C, Resources, A, Fo>(
    cursor: &mut C,
    resources: &mut Resources,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    last_step_score: S::Score,
    acceptor: &mut A,
    forager: &mut Fo,
    requires_move_signatures: bool,
    mut state: CandidateLoopState,
    work: &mut impl crate::stats::choice::Observe,
) -> CandidateLoopState
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    M: Move<S>,
    C: ResourceMoveCursor<S, M, Resources>,
    A: Acceptor<S>,
    Fo: LocalSearchForager<S, M>,
{
    // The control poll reads the wall clock; forwarding every candidate
    // iteration makes it measurable at scale (measured ~9% of wall before
    // batching). The step loop therefore polls once per batch window; a
    // stop stays latched, and per-evaluation interruption still runs on
    // its every-64-evaluations schedule below.
    let mut control_polls = 0usize;
    let mut control_latched = false;
    while !forager.is_quit_early() {
        if state.interrupted {
            break;
        }
        control_polls += 1;
        if !control_latched && control_polls.is_multiple_of(CONTROL_POLL_INTERVAL) {
            control_latched = should_interrupt_before_candidate(step_scope)
                || step_scope
                    .phase_scope_mut()
                    .solver_scope_mut()
                    .should_terminate();
        }
        if control_latched {
            state.interrupted = true;
            break;
        }

        let generation_started = std::time::Instant::now();
        let (candidate, interrupted) = {
            let (director, stop) = step_scope
                .phase_scope_mut()
                .solver_scope_mut()
                .trial_parts();
            let mut scan = super::candidates::Generation {
                work,
                stop,
                interrupted: false,
            };
            let id = cursor.pull_observed(director, resources, &mut scan);
            (id, scan.interrupted)
        };
        state.interrupted |= interrupted;
        let Some(candidate_id) = candidate else {
            if let Some(w) = work.ledger() {
                w.consume(0, Trial::Unscored);
            }
            break;
        };
        let (slot, mov) = record_generated_candidate(
            cursor,
            candidate_id,
            generation_started,
            step_scope,
            &mut state,
        );
        if state.interrupted
            || should_interrupt_before_evaluation(step_scope)
            || step_scope
                .phase_scope_mut()
                .solver_scope_mut()
                .should_terminate()
        {
            if let Some(token) = slot.trace_token {
                step_scope
                    .phase_scope_mut()
                    .record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::InterruptedBeforeEvaluation,
                    );
            }
            if let Some(w) = work.ledger() {
                w.consume(0, Trial::Unscored);
            }
            state.interrupted = true;
            break;
        }
        let started = std::time::Instant::now();
        if let Some(id) = consume_candidate(
            mov,
            step_scope,
            &slot,
            |mov, scope| {
                let (result, record) =
                    trial_on_demand::<_, _, _, _, C, Resources>(mov, scope, last_step_score);
                (
                    account_trial(
                        mov,
                        scope,
                        last_step_score,
                        slot.selector_index,
                        started.elapsed(),
                        result,
                    ),
                    record,
                )
            },
            || started.elapsed(),
            false,
            last_step_score,
            acceptor,
            forager,
            requires_move_signatures,
            &mut state,
            work,
            0,
        ) {
            assert!(cursor.release_candidate(id));
        }
    }
    state
}
pub(super) fn trial_on_demand<S, D, BestCb, M, C, Resources>(
    mov: &crate::heuristic::selector::move_selector::MoveCandidateRef<'_, S, M>,
    scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    reference: S::Score,
) -> (
    crate::phase::localsearch::evaluation::TrialOutcome<S::Score>,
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
    let mut budget = crate::heuristic::r#move::list_kernel::RepairBudget::new(&stop, limit);
    let result = recorded_trial(mov, d, reference, C::trial, &mut budget);
    (result, budget.record)
}
