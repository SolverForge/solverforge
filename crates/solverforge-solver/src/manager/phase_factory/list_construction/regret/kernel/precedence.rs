//! Precedence-aware dispatch and bounded owner-restricted regret work.

use std::cmp::Reverse;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::evaluation::{apply_insertion, evaluate_regret};
use super::{
    precedence_frontier_choice_is_better, RegretAccess, RegretEvaluation, RegretValue,
    OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET,
};
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_placement::OwnerRestriction;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy, StepScope};
use crate::stats::{CandidateTraceDisposition, CandidateTracePullToken};

use super::super::super::graph::{
    build_precedence_graph, downstream_durations, ranked_durations, topological_order,
    FrontierEvent, PrecedenceGraph,
};

pub(super) fn zeroed_slots(count: usize, mut stopped: impl FnMut() -> bool) -> Option<Vec<usize>> {
    if count != 0 && stopped() {
        return None;
    }
    let mut slots = Vec::with_capacity(count);
    while slots.len() < count {
        if !slots.is_empty() && stopped() {
            return None;
        }
        slots.resize((slots.len() + GENERATION_POLL_INTERVAL).min(count), 0);
    }
    Some(slots)
}

fn initial_ready(
    topological: &[usize],
    remaining: &[usize],
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut ready = Vec::with_capacity(topological.len());
    for chunk in topological.chunks(GENERATION_POLL_INTERVAL) {
        if stopped() {
            return None;
        }
        ready.extend(chunk.iter().copied().filter(|&index| remaining[index] == 0));
    }
    Some(ready)
}

pub(super) fn precedence_downstream_by_source<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    stopped: impl Fn() -> bool,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
{
    let downstream = ranked_durations(access, solution, source_index, entries, &stopped)?;
    let mut by_source = zeroed_slots(source_index.source_count(), &stopped)?;
    for (position, &entry) in entries.iter().enumerate() {
        if position.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        *by_source.get_mut(entry)? = downstream[position];
    }
    Some(by_source)
}

fn prepare_frontier<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    entity_count: usize,
    mut stopped: impl FnMut() -> bool,
) -> Result<(Vec<usize>, PrecedenceGraph), PrecedenceOutcome>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
{
    let owners = entries
        .iter()
        .enumerate()
        .map(|(index, &entry)| {
            if index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                return Err(PrecedenceOutcome::Handled);
            }
            match access.owner_restriction(solution, entity_count, source_index.element(entry)) {
                OwnerRestriction::Fixed(owner) if owner < entity_count => Ok(owner),
                OwnerRestriction::Unrestricted
                | OwnerRestriction::Fixed(_)
                | OwnerRestriction::Invalid => Err(PrecedenceOutcome::Unsupported),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut outcome = PrecedenceOutcome::Unsupported;
    let graph = build_precedence_graph(access, solution, source_index, entries, || {
        if stopped() {
            outcome = PrecedenceOutcome::Handled;
            return true;
        }
        false
    })
    .ok_or(outcome)?;
    Ok((owners, graph))
}

#[cfg(test)]
#[path = "../tests/precedence_setup.rs"]
mod setup_tests;

#[cfg(test)]
#[path = "../tests/frontier.rs"]
mod tests;

// Charge the ready width during the topological walk. Even if the budget
// runs out, finish the walk to distinguish a cycle from a wide frontier.
fn frontier_order(
    graph: &mut PrecedenceGraph,
    owners: &[usize],
    mut slots: Vec<usize>,
    mut budget: usize,
    mut stopped: impl FnMut() -> bool,
) -> Option<(Vec<usize>, bool)> {
    let mut ready = zeroed_slots(slots.len(), &mut stopped)?;
    let mut width = 0usize;
    let mut fits = true;
    let order = topological_order(
        &graph.successors,
        &mut graph.predecessor_counts,
        |event| {
            if !fits {
                return;
            }
            match event {
                FrontierEvent::Ready(index) => {
                    let owner = owners[index];
                    ready[owner] += 1;
                    width = width.saturating_add(slots[owner]);
                }
                FrontierEvent::Placed(index) => {
                    if width > budget {
                        fits = false;
                        return;
                    }
                    budget -= width;
                    let owner = owners[index];
                    ready[owner] -= 1;
                    width -= slots[owner];
                    slots[owner] += 1;
                    width += ready[owner];
                }
            }
        },
        stopped,
    )?;
    Some((order, fits))
}

pub(super) enum PrecedenceOutcome {
    Unsupported,
    // Includes cancellation and blocked work. Never replay the original
    // entries after starting the frontier; completion is checked separately.
    Handled,
}

pub(super) fn solve_precedence_frontier_regret<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    slots: Vec<usize>,
    control_policy: StepControlPolicy,
) -> PrecedenceOutcome
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    if entries.is_empty() {
        return PrecedenceOutcome::Handled;
    }
    let (owners, mut graph) = match prepare_frontier(
        access,
        phase_scope.score_director().working_solution(),
        source_index,
        entries,
        slots.len(),
        || phase_scope.solver_scope().work_should_stop(),
    ) {
        Ok(setup) => setup,
        Err(PrecedenceOutcome::Unsupported) => return PrecedenceOutcome::Unsupported,
        Err(PrecedenceOutcome::Handled) => {
            // Settle control for accounting, not to re-decide a transient stop.
            control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
            return PrecedenceOutcome::Handled;
        }
    };
    let entity_count = slots.len();
    let mut interrupted = false;
    let Some((topological, fits)) = frontier_order(
        &mut graph,
        &owners,
        slots,
        OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET / entries.len(),
        || {
            interrupted =
                control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
            interrupted
        },
    ) else {
        return if interrupted {
            PrecedenceOutcome::Handled
        } else {
            PrecedenceOutcome::Unsupported
        };
    };
    if !fits {
        let mut keys = Vec::with_capacity(entries.len());
        for (index, &entry) in entries.iter().enumerate() {
            if index.is_multiple_of(GENERATION_POLL_INTERVAL)
                && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
            {
                return PrecedenceOutcome::Handled;
            }
            keys.push(access.construction_order_key(
                phase_scope.score_director().working_solution(),
                source_index.element(entry),
            ));
        }
        dispatch_ready(
            graph,
            ReadyOrder {
                topological: &topological,
                keys: &keys,
            },
            entity_count,
            &mut (phase_scope, source_index),
            |(phase, _)| control_policy.should_terminate_construction(phase.solver_scope_mut()),
            |(phase, source), position| {
                super::fallback::append_owner(
                    access,
                    phase,
                    entity_count,
                    source.element(entries[position]),
                )
            },
            |(phase, source), position, owner| {
                super::fallback::append_entry(
                    access,
                    phase,
                    source,
                    entries[position],
                    owner,
                    control_policy,
                )
            },
        );
        return PrecedenceOutcome::Handled;
    }
    // The topological walk consumed every incoming edge. Restore its count
    // while visiting that edge for the downstream duration, without a snapshot.
    let Some(downstream) = downstream_durations(
        &graph.successors,
        graph.durations,
        |_, d| d,
        |to| graph.predecessor_counts[to] += 1,
        &topological,
        || control_policy.should_terminate_construction(phase_scope.solver_scope_mut()),
    ) else {
        return PrecedenceOutcome::Handled;
    };
    let mut remaining = graph.predecessor_counts;
    let Some(ready) = initial_ready(&topological, &remaining, || {
        control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
    }) else {
        return PrecedenceOutcome::Handled;
    };
    let mut ready = super::execute::PendingOrder::new(ready);

    while !ready.is_empty() {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        let mut best_choice: Option<(
            RegretValue<S::Score>,
            S::Score,
            usize,
            usize,
            usize,
            usize,
            Option<CandidateTracePullToken>,
        )> = None;
        let mut interrupted = false;
        for (incoming, entry_position) in ready.sweep() {
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                interrupted = true;
                break;
            }
            let entry = entries[entry_position];
            let result = match evaluate_regret(
                access,
                entry,
                source_index,
                entity_count,
                control_policy,
                phase_scope,
            ) {
                RegretEvaluation::Complete(result) => result,
                RegretEvaluation::Interrupted => {
                    interrupted = true;
                    break;
                }
            };
            let Some((regret, owner, position, score, trace_token)) = result else {
                continue;
            };
            let better = match best_choice {
                None => true,
                Some((best_regret, best_score, best_downstream, ..)) => {
                    precedence_frontier_choice_is_better(
                        downstream[entry_position],
                        regret,
                        score,
                        best_downstream,
                        best_regret,
                        best_score,
                    )
                }
            };
            if better {
                if let Some((.., Some(token))) = best_choice.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                best_choice = Some((
                    regret,
                    score,
                    downstream[entry_position],
                    incoming,
                    owner,
                    position,
                    trace_token,
                ));
            } else if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
        }

        if interrupted {
            if let Some((.., Some(token))) = best_choice.take() {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            break;
        }
        let Some((_, score, _, incoming, owner, position, trace_token)) = best_choice else {
            break;
        };
        let entry_position = ready.unlink(incoming);
        let element = source_index.take(entries[entry_position]);
        let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
        step_scope.phase_scope_mut().record_move_accepted();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        step_scope.apply_committed_change(|director| {
            apply_insertion(access, element, owner, position, director);
        });
        step_scope.phase_scope_mut().record_move_applied();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }
        step_scope.set_step_score(score);
        step_scope.complete();
        for (edge, &successor) in graph.successors[entry_position].iter().enumerate() {
            if edge.is_multiple_of(GENERATION_POLL_INTERVAL)
                && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
            {
                return PrecedenceOutcome::Handled;
            }
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                ready.push(successor);
            }
        }
    }
    PrecedenceOutcome::Handled
}

/// The graph's topological walk and each entry's construction order key.
struct ReadyOrder<'a> {
    topological: &'a [usize],
    keys: &'a [i64],
}

// Release successors only after a live, unpinned placement. A blocked
// ready entry stays eligible for reconsideration after the next commit.
fn dispatch_ready<T>(
    mut graph: PrecedenceGraph,
    ReadyOrder { topological, keys }: ReadyOrder<'_>,
    entity_count: usize,
    state: &mut T,
    mut stopped: impl FnMut(&mut T) -> bool,
    mut live_owner: impl FnMut(&T, usize) -> Option<usize>,
    mut commit: impl FnMut(&mut T, usize, usize),
) {
    let Some(buffer) = zeroed_slots(keys.len(), || stopped(state)) else {
        return;
    };
    let Some(downstream) = downstream_durations(
        &graph.successors,
        buffer,
        |index, _| graph.durations[index],
        |to| graph.predecessor_counts[to] += 1,
        topological,
        || stopped(state),
    ) else {
        return;
    };
    let mut remaining = graph.predecessor_counts;
    let Some(mut predecessor_ready) = zeroed_slots(keys.len(), || stopped(state)) else {
        return;
    };
    let Some(mut owner_ready) = zeroed_slots(entity_count, || stopped(state)) else {
        return;
    };
    let Some(mut ready) = initial_ready(topological, &remaining, || stopped(state)) else {
        return;
    };
    while !ready.is_empty() {
        let mut best = None;
        for (position, &entry) in ready.iter().enumerate() {
            if position.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped(state) {
                return;
            }
            let Some(owner) = live_owner(state, entry) else {
                continue;
            };
            let start = predecessor_ready[entry].max(owner_ready[owner]);
            let finish = start.saturating_add(graph.durations[entry]);
            let key = (
                start,
                Reverse(downstream[entry]),
                keys[entry],
                finish,
                entry,
            );
            if best.is_none_or(|(current, _, _)| key < current) {
                best = Some((key, position, owner));
            }
        }
        // The entry index breaks every tie, so ready storage order is irrelevant.
        let Some(((_, _, _, finish, _), ready_position, owner)) = best else {
            break;
        };
        if stopped(state) {
            return;
        }
        let entry_position = ready.swap_remove(ready_position);
        commit(state, entry_position, owner);
        owner_ready[owner] = finish;
        for (edge, &successor) in graph.successors[entry_position].iter().enumerate() {
            if edge != 0 && edge.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped(state) {
                return;
            }
            predecessor_ready[successor] = predecessor_ready[successor].max(finish);
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                ready.push(successor);
            }
        }
    }
}
