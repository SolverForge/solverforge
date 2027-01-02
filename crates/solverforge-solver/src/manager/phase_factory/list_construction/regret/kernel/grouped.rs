//! Regret insertion of a list with element groups.
//!
//! Each round scores every remaining unit's bounded joint placements and
//! commits the unit whose best placement beats its runner-up by the most, so
//! a group's members are always placed together.

use super::super::super::order::order_for_phase;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::super::super::groups::{
    commit_group, construction_units, continue_enumeration, evaluate_group_trial, keep_best_token,
    unit_owners, ConstructionUnit,
};
use super::choice::regret_choice_is_better;
use super::{RegretAccess, RegretValue};
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_groups::{
    JointBounds, JointChoice, JointPlacements, JointSearch, ListElementGroups, ListGroupPlacement,
    Placement,
};
use crate::phase::construction::run_construction_phase;
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepControlPolicy};
use crate::stats::{CandidateTraceDisposition, CandidateTracePullToken, CandidateTraceSource};

#[cfg(test)]
mod tests;

struct UnitChoice<Sc> {
    unit: usize,
    previous: Option<usize>,
    regret: RegretValue<Sc>,
    choice: JointChoice<Sc>,
    token: Option<CandidateTracePullToken>,
}

/// Runs grouped regret insertion as one construction phase.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_regret_grouped<S, A, D, BestCb>(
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
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    run_construction_phase(
        solver_scope,
        0,
        "Regret-Insertion Construction",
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
            let Some(mut units) =
                construction_units(source_index, &ordered, groups, placement, || {
                    phase_scope.solver_scope().work_should_stop()
                })
            else {
                control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
                phase_scope.update_best_solution();
                return;
            };
            if access.entity_count(solution) == 0 {
                phase_scope.update_best_solution();
                return;
            }
            // Reuse the spent source order for successor links. The first
            // sweep builds them while scoring; unlinking a winner never
            // shifts the remaining units or changes their tie order.
            let mut next = ordered;
            next.clear();
            let mut head = 0;
            while head < units.len() {
                if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                    break;
                }
                let mut best: Option<UnitChoice<S::Score>> = None;
                let mut interrupted = false;
                let mut cursor = head;
                let mut previous = None;
                let mut scans = 0;
                while cursor < units.len() {
                    if !continue_enumeration(phase_scope, control_policy, &mut scans) {
                        interrupted = true;
                        break;
                    }
                    let index = cursor;
                    if index == next.len() {
                        next.push(index + 1);
                    }
                    cursor = next[index];
                    let predecessor = previous.replace(index);
                    let unit = &units[index];
                    let Some(outcome) = unit_regret(
                        access,
                        unit,
                        source_index,
                        bounds,
                        control_policy,
                        phase_scope,
                    ) else {
                        interrupted = true;
                        break;
                    };
                    let Some((regret, choice, token)) = outcome else {
                        continue;
                    };
                    let better = best.as_ref().is_none_or(|best| {
                        regret_choice_is_better(
                            regret,
                            choice.score,
                            best.regret,
                            best.choice.score,
                        )
                    });
                    let ignored = if better {
                        best.replace(UnitChoice {
                            unit: index,
                            previous: predecessor,
                            regret,
                            choice,
                            token,
                        })
                        .and_then(|previous| previous.token)
                    } else {
                        token
                    };
                    if let Some(token) = ignored {
                        phase_scope.record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                    }
                }
                if phase_scope.solver_scope().is_terminate_early() {
                    phase_scope.solver_scope_mut().mark_cancelled();
                    interrupted = true;
                }
                if interrupted {
                    if let Some(token) = best.and_then(|best| best.token) {
                        phase_scope.record_candidate_trace_disposition(
                            token,
                            CandidateTraceDisposition::ForagerIgnored,
                        );
                    }
                    break;
                }
                let Some(best) = best else {
                    tracing::warn!("No valid insertion found for remaining groups, stopping");
                    break;
                };
                if let Some(previous) = best.previous {
                    next[previous] = next[best.unit];
                } else {
                    head = next[best.unit];
                }
                let unit = &mut units[best.unit];
                let members = unit.take(source_index);
                unit.members = Default::default();
                commit_group(
                    access,
                    members,
                    best.choice.entity,
                    &best.choice.positions,
                    best.choice.score,
                    best.token,
                    control_policy,
                    phase_scope,
                );
            }
            phase_scope.update_best_solution();
        },
    );
}

/// A unit's best placement and its regret; `None` when interrupted, and
/// `Some(None)` when no owner admits it.
#[allow(clippy::type_complexity)]
fn unit_regret<S, A, D, BestCb>(
    access: &A,
    unit: &ConstructionUnit,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bounds: JointBounds,
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) -> Option<
    Option<(
        RegretValue<S::Score>,
        JointChoice<S::Score>,
        Option<CandidateTracePullToken>,
    )>,
>
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let Some(owners) = unit_owners(access, unit, source_index, phase_scope) else {
        control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
        return None;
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
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                return Placement::Stop;
            }
            let Some((score, token)) = evaluate_group_trial(
                access,
                members.get_or_insert_with(|| unit.take(source_index)),
                first_source,
                entity,
                positions,
                CandidateTraceSource::ListRegretInsertionTrial,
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
    if let Some(members) = members {
        unit.put(source_index, members);
    }
    let token = best_token.and_then(|(_, token)| token);
    match search {
        JointSearch::Interrupted => {
            if let Some(token) = token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            None
        }
        JointSearch::Done { best: None, .. } => Some(None),
        JointSearch::Done {
            best: Some(choice),
            second,
        } => {
            let regret = RegretValue::new(choice.score, second);
            Some(Some((regret, choice, token)))
        }
    }
}
