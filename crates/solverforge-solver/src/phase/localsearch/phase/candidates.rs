//! Candidate state for one local-search step and the parallel window loop.

use crate::heuristic::r#move::list_kernel::RuinUndo;
use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, ResourceMoveCursor,
};
use crate::phase::control::{
    should_interrupt_before_candidate, should_interrupt_before_evaluation, CONTROL_POLL_INTERVAL,
};
use crate::phase::localsearch::evaluation::account_trial;
use crate::phase::localsearch::parallel::{
    evaluate_window, remaining_evaluation_budget, EvaluatorPool, MAX_PARALLEL_EVALUATION_WINDOW,
};
use crate::phase::localsearch::{Acceptor, LocalSearchForager};
use crate::scope::{ProgressCallback, StepScope};
use crate::stats::CandidateTracePullToken;

use super::decision::{
    consume_candidate, discard_window_from, interrupt_window_at, record_generated_candidate,
};
use super::StepMoveLabelCounts;

pub(crate) struct CandidateLoopState {
    pub(super) repair: Option<(CandidateId, RuinUndo)>,
    pub(super) interrupted: bool,
    pub(super) accepted_moves: u64,
    pub(super) generated_moves: u64,
    pub(super) evaluated_moves: u64,
    pub(super) accepted_labels: StepMoveLabelCounts,
    pub(super) accepted_trace_tokens: Vec<(CandidateId, CandidateTracePullToken)>,
}

impl CandidateLoopState {
    pub(super) fn new(interrupted: bool) -> Self {
        Self {
            repair: None,
            interrupted,
            accepted_moves: 0,
            generated_moves: 0,
            evaluated_moves: 0,
            accepted_labels: StepMoveLabelCounts::new(),
            accepted_trace_tokens: Vec::new(),
        }
    }
}

/// The parallel loop: produce a window serially on the main director,
/// evaluate it across the evaluator pool, and consume the results in
/// candidate order through the same checks and decisions.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_candidate_windows<S, D, BestCb, M, C, Resources, A, Fo>(
    cursor: &mut C,
    resources: &mut Resources,
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    last_step_score: S::Score,
    acceptor: &mut A,
    forager: &mut Fo,
    requires_move_signatures: bool,
    evaluators: &mut EvaluatorPool<S, D, M>,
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
    // stop stays latched, and per-evaluation interruption still runs before
    // every consumed candidate.
    // Each pass produces a window of candidates serially on the main
    // director, evaluates it across the evaluator pool, and consumes the
    // results in candidate order through the sequential loop's checks.
    let mut control_polls = 0usize;
    let mut control_latched = false;
    let (mut window, mut results) = evaluators.take_window_buffers();
    let consumed_before = state.evaluated_moves;
    evaluators.begin_step();
    while !forager.is_quit_early() {
        if state.interrupted {
            break;
        }

        // Production: serial, canonical order, main director.
        let capacity = evaluators.window_capacity(remaining_evaluation_budget(
            step_scope.phase_scope().solver_scope(),
        ));
        window.clear();
        let mut exhausted = false;
        let limited = step_scope
            .phase_scope()
            .solver_scope()
            .remaining_trial_scores()
            .is_some();
        let mut on_demand = false;
        while window.len() < capacity {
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

            if let Some(w) = work.ledger() {
                w.slot(window.len());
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
                exhausted = !interrupted && !work.ledger().is_some_and(|w| w.deferred);
                break;
            };
            let (slot, candidate) = record_generated_candidate(
                &*cursor,
                candidate_id,
                generation_started,
                step_scope,
                &mut state,
            );
            window.push(slot);
            if limited
                && match candidate {
                    MoveCandidateRef::Borrowed(m) => C::is_repair(m),
                    MoveCandidateRef::Sequential(pair) => C::is_repair(pair.second()),
                }
            {
                on_demand = true;
                break;
            }
        }
        if window.is_empty() {
            if let Some(w) = work.ledger() {
                w.close_window(exhausted);
            }
            break;
        }

        // Dispatch: the sequential before-evaluation check for the first slot.
        if state.interrupted
            || should_interrupt_before_evaluation(step_scope)
            || step_scope
                .phase_scope_mut()
                .solver_scope_mut()
                .should_terminate()
        {
            if let Some(w) = work.ledger() {
                w.consume(0, crate::stats::choice::Trial::Unscored);
                w.close_window(false);
            }
            interrupt_window_at(cursor, step_scope, &window, 0, 0);
            state.interrupted = true;
            break;
        }

        // Evaluation. A window never exceeds the pool's ceiling, so the
        // borrowed candidates stay in inline storage.
        debug_assert!(window.len() <= MAX_PARALLEL_EVALUATION_WINDOW);
        // A repair may spend the entire remaining score allowance. Dispatch
        // only its fixed-cost prefix and wait for the in-order decision.
        let prefix = window.len() - usize::from(on_demand);
        let candidates: SmallVec<[_; MAX_PARALLEL_EVALUATION_WINDOW]> = window[..prefix]
            .iter()
            .map(|slot| {
                cursor
                    .candidate(slot.id)
                    .expect("window candidate must remain borrowable")
            })
            .collect();
        if candidates.is_empty() {
            results.clear();
        } else {
            let (director, stop) = step_scope
                .phase_scope_mut()
                .solver_scope_mut()
                .trial_parts();
            evaluate_window(
                &stop,
                last_step_score,
                &candidates,
                director,
                evaluators,
                &mut results,
                C::trial,
            );
        }
        if let Some(w) = work.ledger() {
            use crate::phase::localsearch::evaluation::TrialOutcome;
            for (index, (candidate, result)) in candidates.iter().zip(&results).enumerate() {
                let (outcome, _, record) = result.as_ref().expect("every slot has a result");
                w.repair(index, record.edits, record.scores);
                let reason = match outcome {
                    TrialOutcome::NotDoable(reason) => Some(*reason),
                    TrialOutcome::Scored(_) => None,
                    TrialOutcome::Interrupted { scored, applied } => {
                        super::decision::interrupted_work(*scored, *applied)
                    }
                };
                super::decision::account_work(w, index, candidate, reason);
            }
        }
        // The borrowed candidates end here; consumption releases them.
        drop(candidates);

        // Consumption in candidate order.
        for index in 0..window.len() {
            if index > 0 {
                if forager.is_quit_early() {
                    discard_window_from(cursor, step_scope, &window, index, prefix);
                    break;
                }
                if should_interrupt_before_evaluation(step_scope)
                    || step_scope
                        .phase_scope_mut()
                        .solver_scope_mut()
                        .should_terminate()
                {
                    interrupt_window_at(cursor, step_scope, &window, index, prefix);
                    state.interrupted = true;
                    break;
                }
            }
            let mov = cursor
                .candidate(window[index].id)
                .expect("window candidate must remain borrowable");
            let (outcome, elapsed, record) = if index == prefix {
                let start = std::time::Instant::now();
                let (outcome, record) =
                    super::sequential::trial_on_demand::<_, _, _, _, C, Resources>(
                        &mov,
                        step_scope,
                        last_step_score,
                    );
                (outcome, start.elapsed(), record)
            } else {
                results[index].take().expect("dispatched slot has a result")
            };
            if let Some(id) = consume_candidate(
                mov,
                step_scope,
                &window[index],
                |mov, scope| {
                    (
                        account_trial(
                            mov,
                            scope,
                            last_step_score,
                            window[index].selector_index,
                            elapsed,
                            outcome,
                        ),
                        record,
                    )
                },
                || elapsed,
                index < prefix,
                last_step_score,
                acceptor,
                forager,
                requires_move_signatures,
                &mut state,
                work,
                index,
            ) {
                assert!(cursor.release_candidate(id));
            }
            if state.interrupted {
                discard_window_from(cursor, step_scope, &window, index + 1, prefix);
                break;
            }
        }
        // Consumed slots were taken and charged by account_trial. Settle the
        // unused suffix only after the decision, so speculation never cuts
        // the reserved prefix short or feeds the acceptor.
        for (outcome, _, record) in results.iter().flatten() {
            step_scope
                .phase_scope_mut()
                .solver_scope_mut()
                .record_inner_scores(record.scores);
            if outcome.calculated_score() {
                step_scope.phase_scope_mut().record_score_calculation();
            }
        }
        if let Some(w) = work.ledger() {
            // Failed attempts preceding a deferred pull become visible iff
            // consumption reached the point where it asks for that pull.
            w.close_window(
                (exhausted || w.deferred) && !forager.is_quit_early() && !state.interrupted,
            );
        }
        if state.interrupted || exhausted {
            break;
        }
        evaluators.record_window(window.len());
    }

    evaluators.finish_step(state.evaluated_moves - consumed_before);
    evaluators.restore_window_buffers(window, results);
    state
}
pub(super) struct Generation<'a, W, F> {
    pub(super) work: &'a mut W,
    pub(super) stop: F,
    pub(super) interrupted: bool,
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
