//! Canonical Clarke-Wright completion-insertion pass.

use std::collections::BTreeSet;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::owner_assignment::{ClassOwners, OwnerSlot, SavingsFeasibility};
use super::route_state::{route_values, ConstructedRoute};
use super::{
    element_restriction, insertion_delta, ClarkeWrightAccess, CompletionAssignment,
    RuntimeListSourceIndex,
};
use crate::phase::construction::{record_construction_candidate, PendingConstructionMoveTelemetry};
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTracePullToken,
    CandidateTraceSource,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionSelection {
    /// Each element goes to the shortest route with an admitting insertion,
    /// at its first admitting position, ties by lower owner position.
    Balanced,
    /// Each element goes to its cheapest admitting insertion.
    Cheapest,
}

enum Trial {
    Interrupted,
    Infeasible,
    Feasible(i64, Option<CandidateTracePullToken>),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn complete_routes_by_insertion<S, A, D, BestCb>(
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    access: &A,
    source_index: &RuntimeListSourceIndex<A::Element>,
    owner_slots: &[OwnerSlot],
    feasibility: &mut SavingsFeasibility,
    routes: &[ConstructedRoute],
    entity_count: usize,
    selection: CompletionSelection,
    control_policy: StepControlPolicy,
    pending_move_telemetry: &mut PendingConstructionMoveTelemetry,
) -> Option<Vec<(usize, Vec<usize>)>>
where
    S: PlanningSolution,
    A: ClarkeWrightAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let mut assignments = owner_slots
        .iter()
        .map(|slot| CompletionAssignment {
            owner_idx: slot.owner_idx,
            route_indices: Vec::new(),
        })
        .collect::<Vec<_>>();
    let class_owners = ClassOwners::new(owner_slots);
    let mut element_order = Vec::new();
    let route_values_by_source_index = (0..source_index.source_count())
        .map(|index| access.route_value(source_index.element(index)))
        .collect::<Vec<_>>();

    for (route_idx, route) in routes.iter().enumerate() {
        if route.visits.is_empty() {
            continue;
        }
        for (visit_position, &element_idx) in route.visits.iter().enumerate() {
            let solution = phase_scope.score_director().working_solution();
            let element = source_index.element(element_idx);
            let value = [route_values_by_source_index[element_idx]];
            let restriction = element_restriction(access, solution, entity_count, element);
            let feasible_owner_count = feasibility.count_owners_admitting(
                access,
                solution,
                owner_slots,
                &class_owners,
                &value,
                restriction,
            );
            if feasible_owner_count == 0 {
                return None;
            }
            element_order.push((feasible_owner_count, route_idx, visit_position, element_idx));
        }
    }
    element_order.sort_unstable();
    let mut candidate_values = Vec::with_capacity(element_order.len());
    // Balanced selection's key, (route length, assignment position), in
    // order: the first assignment admitting the element is the selected one.
    let mut balanced_order = match selection {
        CompletionSelection::Balanced => (0..assignments.len()).map(|idx| (0, idx)).collect(),
        CompletionSelection::Cheapest => BTreeSet::new(),
    };

    for (_, _, _, element_idx) in element_order {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            return None;
        }
        let mut best: Option<(i64, usize, usize, Option<CandidateTracePullToken>)> = None;
        let element = source_index.element(element_idx);
        let restriction = element_restriction(
            access,
            phase_scope.score_director().working_solution(),
            entity_count,
            element,
        );
        match selection {
            CompletionSelection::Balanced => {
                'assignments: for &(_, assignment_idx) in &balanced_order {
                    let assignment = &assignments[assignment_idx];
                    if !restriction.allows(assignment.owner_idx) {
                        continue;
                    }
                    for insert_idx in 0..=assignment.route_indices.len() {
                        match insertion_trial(
                            phase_scope,
                            access,
                            assignment,
                            insert_idx,
                            element_idx,
                            &route_values_by_source_index,
                            selection,
                            control_policy,
                            &mut candidate_values,
                        ) {
                            Trial::Interrupted => return None,
                            Trial::Infeasible => {}
                            Trial::Feasible(delta, trace_token) => {
                                best = Some((delta, assignment_idx, insert_idx, trace_token));
                                break 'assignments;
                            }
                        }
                    }
                }
            }
            CompletionSelection::Cheapest => {
                for (assignment_idx, assignment) in assignments.iter().enumerate() {
                    if !restriction.allows(assignment.owner_idx) {
                        continue;
                    }
                    for insert_idx in 0..=assignment.route_indices.len() {
                        let (delta, trace_token) = match insertion_trial(
                            phase_scope,
                            access,
                            assignment,
                            insert_idx,
                            element_idx,
                            &route_values_by_source_index,
                            selection,
                            control_policy,
                            &mut candidate_values,
                        ) {
                            Trial::Interrupted => {
                                if let Some((_, _, _, Some(token))) = best.take() {
                                    phase_scope.record_candidate_trace_disposition(
                                        token,
                                        CandidateTraceDisposition::ForagerIgnored,
                                    );
                                }
                                return None;
                            }
                            Trial::Infeasible => continue,
                            Trial::Feasible(delta, trace_token) => (delta, trace_token),
                        };
                        let candidate_key = (delta, assignment.route_indices.len(), assignment_idx);
                        let best_key = best.map(|(delta, assignment_idx, _, _)| {
                            (
                                delta,
                                assignments[assignment_idx].route_indices.len(),
                                assignment_idx,
                            )
                        });
                        if best_key.is_none_or(|best_key| candidate_key < best_key) {
                            if let Some((_, _, _, Some(token))) = best.take() {
                                phase_scope.record_candidate_trace_disposition(
                                    token,
                                    CandidateTraceDisposition::ForagerIgnored,
                                );
                            }
                            best = Some((delta, assignment_idx, insert_idx, trace_token));
                        } else if let Some(token) = trace_token {
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::ForagerIgnored,
                            );
                        }
                    }
                }
            }
        }

        let (_, assignment_idx, insert_idx, trace_token) = best?;
        pending_move_telemetry.record_accepted(phase_scope, trace_token);
        let route_indices = &mut assignments[assignment_idx].route_indices;
        if selection == CompletionSelection::Balanced {
            balanced_order.remove(&(route_indices.len(), assignment_idx));
            balanced_order.insert((route_indices.len() + 1, assignment_idx));
        }
        route_indices.insert(insert_idx, element_idx);
    }

    Some(
        assignments
            .into_iter()
            .filter_map(|assignment| {
                (!assignment.route_indices.is_empty()).then(|| {
                    (
                        assignment.owner_idx,
                        route_values(access, source_index, &assignment.route_indices),
                    )
                })
            })
            .collect(),
    )
}

/// Asks whether `assignment`'s owner admits the element at `insert_idx`,
/// recording the trial as a construction candidate.
#[allow(clippy::too_many_arguments)]
fn insertion_trial<S, A, D, BestCb>(
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    access: &A,
    assignment: &CompletionAssignment,
    insert_idx: usize,
    element_idx: usize,
    route_values_by_source_index: &[usize],
    selection: CompletionSelection,
    control_policy: StepControlPolicy,
    candidate_values: &mut Vec<usize>,
) -> Trial
where
    S: PlanningSolution,
    A: ClarkeWrightAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
        return Trial::Interrupted;
    }
    let owner_idx = assignment.owner_idx;
    let trace_token = phase_scope.record_candidate_operation(
        CandidateTraceSource::ListClarkeWrightCompletionInsertion,
        None,
        insert_idx,
        Some(CandidateTraceConstructionTarget {
            descriptor_index: access.descriptor_index(),
            entity_index: owner_idx,
        }),
        access.descriptor_index(),
        "clarke_wright_completion_insertion_trial",
        [element_idx, owner_idx, insert_idx],
    );
    candidate_values.clear();
    candidate_values.extend(
        assignment.route_indices[..insert_idx]
            .iter()
            .map(|&index| route_values_by_source_index[index]),
    );
    candidate_values.push(route_values_by_source_index[element_idx]);
    candidate_values.extend(
        assignment.route_indices[insert_idx..]
            .iter()
            .map(|&index| route_values_by_source_index[index]),
    );
    let feasible = access.savings_feasible(
        phase_scope.score_director().working_solution(),
        owner_idx,
        candidate_values,
    );
    if let Some(token) = trace_token {
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
        if !feasible {
            phase_scope.record_candidate_trace_disposition(
                token,
                CandidateTraceDisposition::ForagerIgnored,
            );
        }
    }
    record_construction_candidate(
        phase_scope,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    );
    if !feasible {
        return Trial::Infeasible;
    }
    let delta = match selection {
        CompletionSelection::Balanced => 0,
        CompletionSelection::Cheapest => insertion_delta(
            phase_scope.score_director().working_solution(),
            owner_idx,
            &assignment.route_indices,
            insert_idx,
            element_idx,
            access,
            route_values_by_source_index,
        ),
    };
    Trial::Feasible(delta, trace_token)
}
