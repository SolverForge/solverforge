//! Cheapest insertion of a list with element groups.
//!
//! Units go in construction order; each unit takes its best bounded joint
//! placement over every owner it allows, so a group's members are always
//! placed together.

use super::super::order::{order_for_phase, Pending};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::super::groups::{
    commit_group, construction_units, continue_enumeration, evaluate_group_trial, keep_best_token,
    unit_owners,
};
use super::super::ScoredListConstructionAccess;
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_groups::{
    JointBounds, JointPlacements, JointSearch, ListElementGroups, ListGroupPlacement, Placement,
};
use crate::phase::construction::run_construction_phase;
use crate::scope::{ProgressCallback, SolverScope, StepControlPolicy};
use crate::stats::{CandidateTraceDisposition, CandidateTraceSource};

/// Runs grouped cheapest insertion as one construction phase.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cheapest_grouped<S, A, D, BestCb>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
    groups: &ListElementGroups,
    placement: &ListGroupPlacement,
    bounds: JointBounds,
    control_policy: StepControlPolicy,
    solver_scope: &mut SolverScope<'_, S, D, BestCb>,
) where
    S: PlanningSolution,
    S::Score: Copy + Ord,
    A: ScoredListConstructionAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    run_construction_phase(
        solver_scope,
        0,
        "Cheapest-Insertion Construction",
        |phase_scope| {
            let Some(ordered) = order_for_phase(
                source_index.entries(bound_unassigned),
                phase_scope,
                control_policy,
                |solution, element| access.construction_order_key(solution, element),
            ) else {
                return;
            };
            let solution = phase_scope.score_director().working_solution();
            let Some(units) = construction_units(source_index, &ordered, groups, placement, || {
                phase_scope.solver_scope().work_should_stop()
            }) else {
                control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
                phase_scope.update_best_solution();
                return;
            };
            if units.is_empty() || access.entity_count(solution) == 0 {
                phase_scope.calculate_score();
                phase_scope.update_best_solution();
                return;
            }
            let mut pending = Pending::new(0..units.len());
            while let Some(index) = pending.next() {
                let unit = &units[index];
                if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                    break;
                }
                let Some(owners) = unit_owners(access, unit, source_index, phase_scope) else {
                    control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
                    break;
                };
                let first_source = unit.members[0];
                let mut members = None;
                let mut best_token = None;
                let mut trial = 0;
                let mut scans = 0usize;
                let search = JointPlacements::search_controlled(
                    &owners.rows,
                    unit.members.len(),
                    |entity| owners.list_len(entity),
                    bounds,
                    None,
                    phase_scope,
                    |phase| continue_enumeration(phase, control_policy, &mut scans),
                    |phase_scope, entity, positions, _| {
                        if control_policy
                            .should_terminate_construction(phase_scope.solver_scope_mut())
                        {
                            return Placement::Stop;
                        }
                        let Some((score, token)) = evaluate_group_trial(
                            access,
                            members.get_or_insert_with(|| unit.take(source_index)),
                            first_source,
                            entity,
                            positions,
                            CandidateTraceSource::ListCheapestInsertionTrial,
                            trial,
                            phase_scope,
                        ) else {
                            return Placement::Stop;
                        };
                        trial += 1;
                        keep_best_token(&mut best_token, score, token, phase_scope);
                        Placement::Scored(score)
                    },
                );
                let search = if phase_scope.solver_scope().is_terminate_early() {
                    phase_scope.solver_scope_mut().mark_cancelled();
                    JointSearch::Interrupted
                } else {
                    search
                };
                let token = best_token.and_then(|(_, token)| token);
                if let JointSearch::Done {
                    best: Some(choice), ..
                } = search
                {
                    commit_group(
                        access,
                        members.expect("a scored group owns its trial members"),
                        choice.entity,
                        &choice.positions,
                        choice.score,
                        token,
                        control_policy,
                        phase_scope,
                    );
                    pending.committed();
                    continue;
                }
                if let Some(members) = members {
                    unit.put(source_index, members);
                }
                if matches!(search, JointSearch::Interrupted) {
                    if let Some(token) = token {
                        phase_scope.record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                    }
                    break;
                }
                pending.defer(index);
            }
            phase_scope.update_best_solution();
            phase_scope.promote_current_solution_on_score_tie();
        },
    );
}
