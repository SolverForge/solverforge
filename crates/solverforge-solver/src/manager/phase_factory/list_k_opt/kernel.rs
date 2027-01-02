//! Canonical route-local k-opt execution: exact 2-opt here, k from 3 to 5
//! in [`super::general`].
//!
//! The public function-pointer facade and compiled `RuntimeListSlot` both
//! implement [`ListKOptAccess`].  This module owns the only candidate order,
//! acceptance, trace, and committed-mutation loop for the family.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::super::distance_arithmetic::sum_two;
use crate::heuristic::r#move::k_opt_reconnection::reconnection_patterns;
use crate::phase::construction::{
    record_construction_candidate, run_construction_phase, PendingConstructionMoveTelemetry,
};
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepControlPolicy, StepScope};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTraceSource,
};

/// The declaration-resolved route operations used by canonical list K-opt.
///
/// Implementations provide only data access and mutation.  The kernel owns
/// candidate enumeration, tie/order behavior, feasibility handling, tracing,
/// and score lifecycle so static and compiled runtime paths cannot drift.
pub(crate) trait ListKOptAccess<S> {
    fn descriptor_index(&self) -> usize;
    fn entity_count(&self, solution: &S) -> usize;
    fn route_values(&self, solution: &S, entity_index: usize) -> Vec<usize>;
    fn replace_route(&self, solution: &mut S, entity_index: usize, route: Vec<usize>);
    fn route_depot(&self, solution: &S, entity_index: usize) -> usize;
    fn route_distance(&self, solution: &S, entity_index: usize, from: usize, to: usize) -> i64;
    fn route_feasible(&self, solution: &S, entity_index: usize, route: &[usize]) -> bool;
}

/// Runs the one canonical list K-opt kernel.
///
/// `k` is 2 to 5; callers validate it. The caller supplies a fully resolved
/// access object; source binding is deliberately absent because K-opt never
/// consumes an assignment source stream.
pub(crate) fn run_list_k_opt<S, A, D, BestCb>(
    access: &A,
    k: usize,
    control_policy: StepControlPolicy,
    solver_scope: &mut SolverScope<'_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: ListKOptAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    run_construction_phase(solver_scope, 0, "List K-Opt", |phase_scope| {
        run_list_k_opt_in_phase(access, k, control_policy, phase_scope);
    });
}

fn run_list_k_opt_in_phase<S, A, D, BestCb>(
    access: &A,
    k: usize,
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: ListKOptAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    assert!(
        (2..=5).contains(&k),
        "list k-opt supports k from 2 to 5, got {k}"
    );

    let n_entities = {
        let solution = phase_scope.score_director().working_solution();
        access.entity_count(solution)
    };

    if n_entities == 0 {
        phase_scope.calculate_score();
        phase_scope.update_best_solution();
        return;
    }

    let descriptor_index = access.descriptor_index();

    let mut patterns = None;
    'entities: for entity_idx in 0..n_entities {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        if crate::pinning::entity_is_pinned(
            phase_scope.score_director(),
            descriptor_index,
            entity_idx,
        ) {
            continue;
        }
        let (depot, mut route) = {
            let solution = phase_scope.score_director().working_solution();
            let depot = access.route_depot(solution, entity_idx);
            let route = access.route_values(solution, entity_idx);
            (depot, route)
        };

        let n = route.len();
        if n < 4 {
            continue;
        }

        let mut changed = false;
        let mut interrupted = false;
        let mut pending_move_telemetry = PendingConstructionMoveTelemetry::default();

        if k > 2 {
            (changed, interrupted) = super::general::polish_route(
                access,
                k,
                patterns
                    .get_or_insert_with(|| reconnection_patterns(k))
                    .as_ref(),
                control_policy,
                phase_scope,
                entity_idx,
                depot,
                &mut route,
                &mut pending_move_telemetry,
            );
        } else {
            // 2-opt: try all (i, j) segment reversals.
            loop {
                let mut improved = false;
                for i in 0..n - 1 {
                    let a = if i == 0 { depot } else { route[i - 1] };
                    let b = route[i];
                    for j in i + 1..n {
                        if control_policy
                            .should_terminate_construction(phase_scope.solver_scope_mut())
                        {
                            interrupted = true;
                            break;
                        }
                        let c = route[j];
                        let e = if j + 1 < n { route[j + 1] } else { depot };
                        let trace_token = phase_scope.record_candidate_operation(
                            CandidateTraceSource::ListKOptReconnection,
                            None,
                            j,
                            Some(CandidateTraceConstructionTarget {
                                descriptor_index,
                                entity_index: entity_idx,
                            }),
                            descriptor_index,
                            "list_k_opt_reconnection",
                            [
                                entity_idx as u64,
                                i as u64,
                                j as u64,
                                a as u64,
                                b as u64,
                                c as u64,
                                e as u64,
                            ],
                        );
                        // Accept if reversing [i..=j] reduces distance.
                        let solution = phase_scope.score_director().working_solution();
                        let proposed_distance = sum_two(
                            access.route_distance(solution, entity_idx, a, c),
                            access.route_distance(solution, entity_idx, b, e),
                        );
                        let current_distance = sum_two(
                            access.route_distance(solution, entity_idx, a, b),
                            access.route_distance(solution, entity_idx, c, e),
                        );
                        if let Some(token) = trace_token {
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::Evaluated,
                            );
                        }
                        record_construction_candidate(
                            phase_scope,
                            std::time::Duration::ZERO,
                            std::time::Duration::ZERO,
                        );
                        if proposed_distance < current_distance {
                            route[i..=j].reverse();
                            if !access.route_feasible(
                                phase_scope.score_director().working_solution(),
                                entity_idx,
                                &route,
                            ) {
                                route[i..=j].reverse();
                                if let Some(token) = trace_token {
                                    phase_scope.record_candidate_trace_disposition(
                                        token,
                                        CandidateTraceDisposition::ForagerIgnored,
                                    );
                                }
                                continue;
                            }
                            pending_move_telemetry.record_accepted(phase_scope, trace_token);
                            improved = true;
                            changed = true;
                        } else if let Some(token) = trace_token {
                            phase_scope.record_candidate_trace_disposition(
                                token,
                                CandidateTraceDisposition::ForagerIgnored,
                            );
                        }
                    }
                    if interrupted {
                        break;
                    }
                }
                if interrupted || !improved {
                    break;
                }
            }
        }

        if interrupted {
            pending_move_telemetry.record_discarded(phase_scope);
            break 'entities;
        }

        if changed {
            let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
            step_scope.apply_committed_change(|sd| {
                sd.before_variable_changed(descriptor_index, entity_idx);
                access.replace_route(sd.working_solution_mut(), entity_idx, route);
                sd.after_variable_changed(descriptor_index, entity_idx);
            });
            pending_move_telemetry.record_committed(step_scope.phase_scope_mut());
            let step_score = step_scope.calculate_score();
            step_scope.set_step_score(step_score);
            step_scope.complete();
        }
    }

    phase_scope.update_best_solution();
}
