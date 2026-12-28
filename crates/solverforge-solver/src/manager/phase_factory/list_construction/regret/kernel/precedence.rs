//! Precedence-aware dispatch and bounded owner-restricted regret work.

use std::cmp::Reverse;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::evaluation::{apply_insertion, evaluate_owner_regret};
use super::{
    precedence_frontier_choice_is_better, source_position_by_index, RegretAccess, RegretEvaluation,
    RegretValue, OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET,
};
use crate::builder::context::{RuntimeListSourceIndex, SourceElement};
use crate::list_placement::OwnerRestriction;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy, StepScope};
use crate::stats::{CandidateTraceDisposition, CandidateTracePullToken};

struct PrecedenceGraph {
    successors: Vec<Vec<usize>>,
    predecessor_counts: Vec<usize>,
    durations: Vec<usize>,
}

fn build_precedence_graph<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[SourceElement<A::Element>],
) -> Option<PrecedenceGraph>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
{
    if entries.is_empty() {
        return Some(PrecedenceGraph {
            successors: Vec::new(),
            predecessor_counts: Vec::new(),
            durations: Vec::new(),
        });
    }
    let positions = source_position_by_index(source_index.source_count(), entries)?;
    let durations = entries
        .iter()
        .map(|entry| access.precedence_duration(solution, &entry.element))
        .collect::<Option<Vec<_>>>()?;
    let mut successors = vec![Vec::new(); entries.len()];
    let mut predecessor_counts = vec![0usize; entries.len()];
    let mut successor_sources = Vec::new();
    for (from_position, entry) in entries.iter().enumerate() {
        successor_sources.clear();
        if !access.extend_precedence_successor_source_indices(
            solution,
            &entry.element,
            source_index,
            &mut successor_sources,
        ) {
            return None;
        }
        for successor_source in &successor_sources {
            if let Some(Some(to_position)) = positions.get(*successor_source) {
                successors[from_position].push(*to_position);
                predecessor_counts[*to_position] += 1;
            }
        }
    }
    Some(PrecedenceGraph {
        successors,
        predecessor_counts,
        durations,
    })
}

pub(super) fn topological_order(
    successors: &[Vec<usize>],
    predecessor_counts: &[usize],
) -> Option<Vec<usize>> {
    let mut remaining = predecessor_counts.to_vec();
    let mut ready = remaining
        .iter()
        .enumerate()
        .filter_map(|(index, &count)| (count == 0).then_some(index))
        .collect::<Vec<_>>();
    let mut order = Vec::with_capacity(successors.len());
    while let Some(index) = ready.pop() {
        order.push(index);
        for &successor in &successors[index] {
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                ready.push(successor);
            }
        }
    }
    (order.len() == successors.len()).then_some(order)
}

pub(super) fn downstream_durations(
    successors: &[Vec<usize>],
    durations: &[usize],
    topological_order: &[usize],
) -> Vec<usize> {
    let mut downstream = durations.to_vec();
    for &index in topological_order.iter().rev() {
        let tail = successors[index]
            .iter()
            .map(|&successor| downstream[successor])
            .max()
            .unwrap_or(0);
        downstream[index] = durations[index].saturating_add(tail);
    }
    downstream
}

pub(super) fn precedence_downstream_by_source<S, A>(
    access: &A,
    solution: &S,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[SourceElement<A::Element>],
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
{
    let graph = build_precedence_graph(access, solution, source_index, entries)?;
    let order = topological_order(&graph.successors, &graph.predecessor_counts)?;
    let downstream = downstream_durations(&graph.successors, &graph.durations, &order);
    let mut by_source = vec![0usize; source_index.source_count()];
    for (position, entry) in entries.iter().enumerate() {
        *by_source.get_mut(entry.source_index)? = downstream[position];
    }
    Some(by_source)
}

fn fixed_owners<S, A>(
    access: &A,
    solution: &S,
    entries: &[SourceElement<A::Element>],
    entity_count: usize,
) -> Option<Vec<usize>>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
{
    entries
        .iter()
        .map(
            |entry| match access.owner_restriction(solution, entity_count, &entry.element) {
                OwnerRestriction::Fixed(owner) if owner < entity_count => Some(owner),
                OwnerRestriction::Unrestricted
                | OwnerRestriction::Fixed(_)
                | OwnerRestriction::Invalid => None,
            },
        )
        .collect()
}

#[cfg(test)]
#[path = "../tests/frontier.rs"]
mod tests;

// Track the number of insertion slots across the entire ready frontier.
// A placement lengthens only its owner's route. The order is the same
// deterministic topological walk used to calculate downstream durations.
fn frontier_fits_budget(
    graph: &PrecedenceGraph,
    order: &[usize],
    owners: &[usize],
    mut slots: Vec<usize>,
    mut budget: usize,
    mut stopped: impl FnMut() -> bool,
) -> Option<bool> {
    let mut remaining = graph.predecessor_counts.to_vec();
    let mut ready = vec![0usize; slots.len()];
    let mut width = 0usize;
    for (index, &count) in remaining.iter().enumerate() {
        if count == 0 {
            ready[owners[index]] += 1;
            width = width.saturating_add(slots[owners[index]]);
        }
    }
    for &index in order {
        if stopped() {
            return None;
        }
        if width > budget {
            return Some(false);
        }
        budget -= width;
        let owner = owners[index];
        ready[owner] -= 1;
        width -= slots[owner];
        slots[owner] += 1;
        width += ready[owner];
        for &successor in &graph.successors[index] {
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                let next = owners[successor];
                ready[next] += 1;
                width = width.saturating_add(slots[next]);
            }
        }
    }
    Some(true)
}

pub(super) enum PrecedenceOutcome {
    Unsupported,
    Append(Vec<(usize, usize)>),
    // Includes cancellation and blocked work. Never replay the original
    // entries after starting the frontier; completion is checked separately.
    Handled,
}

pub(super) fn solve_precedence_frontier_regret<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &RuntimeListSourceIndex<A::Element>,
    entries: &[SourceElement<A::Element>],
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
    let solution = phase_scope.score_director().working_solution();
    let Some(owners) = fixed_owners(access, solution, entries, slots.len()) else {
        return PrecedenceOutcome::Unsupported;
    };
    let Some(graph) = build_precedence_graph(access, solution, source_index, entries) else {
        return PrecedenceOutcome::Unsupported;
    };
    let Some(topological) = topological_order(&graph.successors, &graph.predecessor_counts) else {
        return PrecedenceOutcome::Unsupported;
    };
    let entity_count = slots.len();
    match frontier_fits_budget(
        &graph,
        &topological,
        &owners,
        slots,
        OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET / entries.len(),
        || control_policy.should_terminate_construction(phase_scope.solver_scope_mut()),
    ) {
        None => return PrecedenceOutcome::Handled,
        Some(false) => {
            let mut keys = Vec::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                if index.is_multiple_of(GENERATION_POLL_INTERVAL)
                    && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
                {
                    return PrecedenceOutcome::Handled;
                }
                keys.push(access.construction_order_key(
                    phase_scope.score_director().working_solution(),
                    &entry.element,
                ));
            }
            return precedence_dispatch_order(
                graph,
                &topological,
                &owners,
                entity_count,
                &keys,
                || control_policy.should_terminate_construction(phase_scope.solver_scope_mut()),
            )
            .map_or(PrecedenceOutcome::Handled, PrecedenceOutcome::Append);
        }
        Some(true) => {}
    }
    let downstream = downstream_durations(&graph.successors, &graph.durations, &topological);
    let mut remaining = graph.predecessor_counts;
    let mut ready = topological
        .iter()
        .copied()
        .filter(|&index| remaining[index] == 0)
        .collect::<Vec<_>>();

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
        for (ready_position, &entry_position) in ready.iter().enumerate() {
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                interrupted = true;
                break;
            }
            let entry = &entries[entry_position];
            let owner = owners[entry_position];
            let result =
                match evaluate_owner_regret(access, entry, owner, control_policy, phase_scope) {
                    RegretEvaluation::Complete(result) => result,
                    RegretEvaluation::Interrupted => {
                        interrupted = true;
                        break;
                    }
                };
            let Some((regret, position, score, trace_token)) = result else {
                continue;
            };
            let better = match best_choice {
                None => true,
                Some((best_regret, best_score, best_downstream, _, _, _, _)) => {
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
                if let Some((_, _, _, _, _, _, Some(token))) = best_choice.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                best_choice = Some((
                    regret,
                    score,
                    downstream[entry_position],
                    ready_position,
                    entry_position,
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
            if let Some((_, _, _, _, _, _, Some(token))) = best_choice.take() {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            break;
        }
        let Some((_, score, _, ready_position, entry_position, position, trace_token)) =
            best_choice
        else {
            break;
        };
        ready.remove(ready_position);
        let entry = &entries[entry_position];
        let owner = owners[entry_position];
        let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
        step_scope.phase_scope_mut().record_move_accepted();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        step_scope.apply_committed_change(|director| {
            apply_insertion(access, entry, owner, position, director);
        });
        step_scope.phase_scope_mut().record_move_applied();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }
        step_scope.set_step_score(score);
        step_scope.complete();
        for &successor in &graph.successors[entry_position] {
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                ready.push(successor);
            }
        }
    }
    PrecedenceOutcome::Handled
}

fn precedence_dispatch_order(
    graph: PrecedenceGraph,
    topological: &[usize],
    owners: &[usize],
    entity_count: usize,
    keys: &[i64],
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<(usize, usize)>> {
    let downstream = downstream_durations(&graph.successors, &graph.durations, topological);
    let mut remaining = graph.predecessor_counts;
    let mut predecessor_ready = vec![0usize; owners.len()];
    let mut owner_ready = vec![0usize; entity_count];
    let mut ready = topological
        .iter()
        .copied()
        .filter(|&index| remaining[index] == 0)
        .collect::<Vec<_>>();
    let mut order = Vec::with_capacity(owners.len());
    while !ready.is_empty() {
        let mut best = None;
        for (position, &entry) in ready.iter().enumerate() {
            if position.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                return None;
            }
            let start = predecessor_ready[entry].max(owner_ready[owners[entry]]);
            let finish = start.saturating_add(graph.durations[entry]);
            let key = (
                start,
                Reverse(downstream[entry]),
                keys[entry],
                finish,
                entry,
            );
            if best.is_none_or(|(current, _)| key < current) {
                best = Some((key, position));
            }
        }
        // The entry index breaks every tie, so ready storage order is irrelevant.
        let ((_, _, _, finish, _), ready_position) = best?;
        let entry_position = ready.swap_remove(ready_position);
        let owner = owners[entry_position];
        owner_ready[owner] = finish;
        order.push((entry_position, owner));
        for (edge, &successor) in graph.successors[entry_position].iter().enumerate() {
            if edge != 0 && edge.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
                return None;
            }
            predecessor_ready[successor] = predecessor_ready[successor].max(finish);
            remaining[successor] -= 1;
            if remaining[successor] == 0 {
                ready.push(successor);
            }
        }
    }
    (order.len() == owners.len()).then_some(order)
}
