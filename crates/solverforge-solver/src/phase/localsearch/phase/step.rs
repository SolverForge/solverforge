//! One complete local-search step around the shared candidate-stream kernel.

use std::time::Instant;

use rand::RngExt;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use super::StepSource;
use crate::heuristic::r#move::Move;
use crate::heuristic::selector::move_selector::{
    MoveCandidateRef, MoveStreamContext, ResourceMoveCursor,
};
use crate::phase::control::{
    settle_search_interrupt, should_interrupt_after_step, should_interrupt_before_candidate,
    StepInterrupt,
};
use crate::phase::localsearch::{Acceptor, CursorResources, LocalSearchForager};
use crate::scope::{PendingControl, PhaseScope, ProgressCallback, StepScope};
use crate::stats::{AppliedMoveTelemetry, CandidateTraceDisposition};
use std::borrow::BorrowMut;

use super::candidates::CandidateLoopState;
use super::evaluator::StepEvaluator;
use super::take_trace_token;

pub(super) enum StepOutcome {
    Continue,
    Restart,
    Terminate,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_step<S, Tag, R, Source, A, Fo, D, BestCb, E>(
    move_source: &mut Source,
    resources: &mut R,
    acceptor: &mut A,
    forager: &mut Fo,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    last_step_score: &mut S::Score,
    evaluator: &mut E,
    work: &mut impl super::feedback::Feedback<S::Score>,
) -> StepOutcome
where
    S: PlanningSolution,
    Source: StepSource<S, Tag, R>,
    A: Acceptor<S>,
    Fo: for<'a> LocalSearchForager<S, Source::Move<'a>>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
    E: for<'a> StepEvaluator<S, D, Source::Move<'a>>,
{
    work.begin_step(*last_step_score);
    let mut step_scope = StepScope::new(phase_scope);
    evaluator.step_started(step_scope.phase_scope().solver_scope());

    /* Reset forager and acceptor for this step.
    Pass best and last-step scores so foragers that implement
    pick-early-on-improvement strategies know their reference targets.
    */
    let best_score = step_scope
        .phase_scope()
        .solver_scope()
        .best_score()
        .copied()
        .unwrap_or(*last_step_score);
    let step_index = step_scope.step_index();
    let step_seed = step_scope
        .phase_scope_mut()
        .solver_scope_mut()
        .rng()
        .random::<u64>();
    forager.step_started(best_score, *last_step_score, step_seed);
    acceptor.step_started();
    let requires_move_signatures = acceptor.requires_move_signatures();

    let interrupted = should_interrupt_before_candidate(&step_scope);
    let generation_started = Instant::now();
    let mut stream_context =
        MoveStreamContext::new(step_index, step_seed, forager.accepted_count_limit())
            .at_generation(
                step_scope
                    .phase_scope()
                    .solver_scope()
                    .working_solution_generation(),
            )
            .with_move_signatures(requires_move_signatures);
    stream_context.bias = work.bias();
    #[cfg(test)]
    if step_scope
        .phase_scope()
        .solver_scope()
        .stats()
        .freeze_plateau_order
    {
        stream_context.bias = crate::heuristic::selector::move_selector::SearchBias::Ordinary;
    }
    let mut storage = Source::Storage::default();
    let (mut cursor, mut view) = move_source.open_step(
        resources,
        &mut storage,
        step_scope.score_director(),
        stream_context,
    );
    let resources = view.borrow_mut();
    step_scope
        .phase_scope_mut()
        .record_generation_time(generation_started.elapsed());

    let CandidateLoopState {
        repair,
        mut interrupted,
        accepted_moves,
        generated_moves,
        evaluated_moves,
        accepted_labels,
        mut accepted_trace_tokens,
    } = evaluator.evaluate_candidates(
        &mut cursor,
        resources,
        &mut step_scope,
        *last_step_score,
        acceptor,
        forager,
        requires_move_signatures,
        CandidateLoopState::new(interrupted),
        work,
    );
    resources.flush_step_telemetry(step_scope.phase_scope_mut().stats_mut());

    // Select first, then settle control before publishing the decision or
    // replaying any edits on the replicas. A queued change invalidates it.
    let selected = forager.pick_move_index();
    #[cfg(test)]
    if repair.is_some() && selected.is_some() {
        if let Some(hook) = super::REPAIR_PICKED.take() {
            hook(
                step_scope
                    .phase_scope()
                    .solver_scope()
                    .working_solution_generation(),
            );
        }
    }
    if !interrupted && should_interrupt_after_step(&step_scope) {
        interrupted = true;
    }

    let commit_interrupted_config_step = interrupted
        && accepted_moves > 0
        && matches!(
            step_scope.pending_control(),
            PendingControl::ConfigTerminationRequested
        );
    if interrupted && !commit_interrupted_config_step {
        match settle_search_interrupt(&mut step_scope) {
            StepInterrupt::Restart => {
                record_ignored_trace_tokens(&mut step_scope, &mut accepted_trace_tokens);
                return StepOutcome::Restart;
            }
            StepInterrupt::TerminatePhase => {
                record_ignored_trace_tokens(&mut step_scope, &mut accepted_trace_tokens);
                return StepOutcome::Terminate;
            }
        }
    }

    // The online forager retains only the selected candidate.
    let mut accepted_move_signature = None;
    if let Some((selected_index, selected_score)) = selected {
        if let Some((id, _)) = &repair {
            assert_eq!(*id, selected_index);
            let current = step_scope
                .phase_scope()
                .solver_scope()
                .working_solution_generation();
            if stream_context.committed_generation.is_none()
                || stream_context.committed_generation
                    != std::num::NonZeroU64::new(current.wrapping_add(1))
            {
                record_ignored_trace_tokens(&mut step_scope, &mut accepted_trace_tokens);
                return StepOutcome::Restart;
            }
        }
        let selector_index = cursor.selector_index(selected_index);
        // Only unresolved intervals need ownership before winner metadata.
        // Cartesian cursors still commit their retained children directly.
        let prefix = repair
            .as_ref()
            .and_then(|(_, record)| record.scalar_end)
            .map(|end| {
                let mut mov = cursor.take_candidate(selected_index);
                Source::Cursor::select_prefix(&mut mov, end);
                mov
            });
        if requires_move_signatures && prefix.is_none() {
            accepted_move_signature = cursor.take_retained_signature(selected_index);
        }
        let selected_move = match &prefix {
            Some(mov) => MoveCandidateRef::Borrowed(mov),
            None => cursor
                .candidate(selected_index)
                .expect("selected candidate id must remain borrowable until commit"),
        };
        let placements = repair.and_then(|(_, record)| record.placements);
        let selected_trace_token = take_trace_token(&mut accepted_trace_tokens, selected_index);
        if let Some(token) = selected_trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        record_ignored_trace_tokens(&mut step_scope, &mut accepted_trace_tokens);
        let selected_move_label = selected_move.telemetry_label();
        if requires_move_signatures && accepted_move_signature.is_none() {
            // Ordinary moves and resolved intervals have no preview signature.
            accepted_move_signature = Some(
                selected_move
                    .tabu_signature(step_scope.score_director())
                    .into_owned(),
            );
        }
        let previous_score = *last_step_score;
        evaluator.step_selected(
            |director| {
                if let Some(steps) = &placements {
                    let mov = match &selected_move {
                        MoveCandidateRef::Borrowed(mov) => *mov,
                        MoveCandidateRef::Sequential(pair) => {
                            pair.apply_before_last(director);
                            pair.second()
                        }
                    };
                    Source::Cursor::replay(mov, steps, director);
                } else {
                    selected_move.do_move(director);
                }
            },
            selected_score,
        );
        if let Some(w) = work.ledger().filter(|w| w.protect_effects) {
            let mut region = None;
            w.membership.begin(stream_context.committed_generation);
            selected_move.for_each_affected_entity(&mut |edit| {
                region.get_or_insert((edit.descriptor_index, edit.entity_index));
                if !w.families.is_empty() {
                    let scalar = step_scope
                        .score_director()
                        .solution_descriptor()
                        .entity_descriptors
                        .get(edit.descriptor_index)
                        .and_then(|e| e.find_variable(edit.variable_name))
                        .is_some_and(|v| !v.variable_type.is_list());
                    w.membership
                        .touch(edit.descriptor_index, edit.entity_index, scalar);
                }
            });
            w.penalties
                .commit(stream_context.committed_generation, |index| {
                    let director = step_scope.score_director();
                    let model = director.solution_descriptor();
                    selected_move.for_each_affected_entity(&mut |edit| {
                        let scalar = model
                            .entity_descriptors
                            .get(edit.descriptor_index)
                            .and_then(|entity| entity.find_variable(edit.variable_name))
                            .is_some_and(|variable| !variable.variable_type.is_list());
                        index.changed_with_shadows(
                            director.working_solution(),
                            edit.descriptor_index,
                            edit.entity_index,
                            scalar,
                        );
                    });
                });
            let prefix_signature = prefix
                .as_ref()
                .filter(|_| !requires_move_signatures)
                .map(|mov| mov.tabu_signature(step_scope.score_director()));
            if let Some(signature) = accepted_move_signature
                .as_ref()
                .or(prefix_signature.as_deref())
            {
                use std::hash::{Hash, Hasher};
                let mut hash = solverforge_core::fast_hash::FastHasher::default();
                signature.scope().hash(&mut hash);
                signature.move_id().hash(&mut hash);
                work.fingerprint(hash.finish());
            }
            work.region(region);
        }
        step_scope.apply_committed_change(|score_director| {
            if let Some(winner) = prefix {
                winner.do_move(score_director);
            } else if let Some(steps) = placements {
                let winner = cursor.take_candidate(selected_index);
                Source::Cursor::replay(&winner, &steps, score_director);
            } else {
                cursor.apply_owned_candidate(selected_index, score_director);
            }
        });
        evaluator.step_committed(
            step_scope
                .phase_scope()
                .solver_scope()
                .working_solution_generation(),
        );
        if let Some(token) = selected_trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }
        if let Some(selector_index) = selector_index {
            step_scope
                .phase_scope_mut()
                .record_selector_move_applied(selector_index);
        } else {
            step_scope.phase_scope_mut().record_move_applied();
        }
        step_scope.set_step_score(selected_score);
        let score_improvement = if previous_score.is_feasible() && selected_score > previous_score {
            selected_score.to_scalar() - previous_score.to_scalar()
        } else {
            0.0
        };
        step_scope
            .phase_scope_mut()
            .record_move_kind_applied(selected_move_label, score_improvement);
        if step_scope.phase_scope().can_record_applied_move_trace() {
            let score_before = previous_score.to_scalar();
            let score_after = selected_score.to_scalar();
            step_scope
                .phase_scope_mut()
                .record_applied_move_trace(AppliedMoveTelemetry {
                    step_index,
                    move_label: selected_move_label,
                    selected_candidate_index: selected_index.index(),
                    moves_generated_this_step: generated_moves,
                    moves_evaluated_this_step: evaluated_moves,
                    moves_accepted_this_step: accepted_moves,
                    moves_forager_ignored_this_step: accepted_moves.saturating_sub(1),
                    score_before,
                    score_after,
                    score_delta: score_after - score_before,
                    hard_feasible_before: previous_score.is_feasible(),
                    hard_feasible_after: selected_score.is_feasible(),
                });
        }

        *last_step_score = selected_score;
        step_scope.phase_scope_mut().update_best_solution();
        work.committed(
            selected_index.index(),
            previous_score,
            best_score,
            selected_score,
            step_scope
                .phase_scope()
                .solver_scope()
                .best_score()
                .copied(),
        );
        if accepted_moves > 1 {
            step_scope
                .phase_scope_mut()
                .record_moves_forager_ignored(accepted_moves - 1);
            accepted_labels.for_each_ignored_except_selected(
                Some(selected_move_label),
                |label, count| {
                    step_scope
                        .phase_scope_mut()
                        .record_move_kind_forager_ignored(label, count);
                },
            );
        }
    } else if accepted_moves > 0 {
        record_ignored_trace_tokens(&mut step_scope, &mut accepted_trace_tokens);
        step_scope
            .phase_scope_mut()
            .record_moves_forager_ignored(accepted_moves);
        accepted_labels.for_each_ignored_except_selected(None, |label, count| {
            step_scope
                .phase_scope_mut()
                .record_move_kind_forager_ignored(label, count);
        });
    }
    /* else: no accepted moves this step — that's fine, the acceptor
    history still needs to advance so Late Acceptance / SA / etc.
    can eventually escape the local optimum.
    */

    /* Always notify acceptor that step ended. For stateful acceptors
    (Late Acceptance, Simulated Annealing, Great Deluge, SCHC),
    the history must advance every step — even steps where no move
    was accepted — otherwise the acceptor state stalls.
    */
    acceptor.step_ended(last_step_score, accepted_move_signature);

    step_scope.complete();
    StepOutcome::Continue
}

fn record_ignored_trace_tokens<S, D, BestCb>(
    step_scope: &mut StepScope<'_, '_, '_, S, D, BestCb>,
    tokens: &mut Vec<(
        crate::heuristic::selector::move_selector::CandidateId,
        crate::stats::CandidateTracePullToken,
    )>,
) where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    for (_, token) in tokens.drain(..) {
        step_scope
            .phase_scope_mut()
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::ForagerIgnored);
    }
}
