//! Canonical source-indexed round-robin list construction.

use super::super::order::{order_for_phase, Pending};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::RuntimeListSourceIndex;
use crate::list_placement::OwnerRestriction;
use crate::phase::construction::{record_construction_candidate, run_construction_phase};
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepControlPolicy, StepScope};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTraceSource,
};

/// The resolved operations used by canonical round-robin construction.
///
/// This is intentionally just an access protocol.  Static public phases and
/// compiled `RuntimeListSlot` instances supply storage-specific reads and
/// writes, while this kernel owns ordering, owner policy, candidate trace, and
/// mandatory-construction control flow exactly once.
pub(crate) trait RoundRobinAccess<S> {
    type Element: Send + Sync + 'static;

    fn descriptor_index(&self) -> usize;
    fn entity_count(&self, solution: &S) -> usize;
    fn construction_order_key(&self, solution: &S, element: &Self::Element) -> i64;
    fn owner_restriction(
        &self,
        solution: &S,
        entity_count: usize,
        element: &Self::Element,
    ) -> OwnerRestriction;
    fn append_element(&self, solution: &mut S, entity_index: usize, element: Self::Element);
}

/// Runs the one canonical round-robin construction algorithm over a frozen
/// source stream.
pub(crate) fn run_round_robin<S, A, D, BestCb>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
    control_policy: StepControlPolicy,
    solver_scope: &mut SolverScope<'_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: RoundRobinAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    run_construction_phase(
        solver_scope,
        0,
        "Round-Robin List Construction",
        |phase_scope| {
            run_round_robin_in_phase(
                access,
                source_index,
                bound_unassigned,
                control_policy,
                phase_scope,
            );
        },
    );
}

fn run_round_robin_in_phase<S, A, D, BestCb>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: RoundRobinAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let n_entities = access.entity_count(phase_scope.score_director().working_solution());

    if n_entities == 0 || source_index.source_count() == 0 {
        phase_scope.calculate_score();
        phase_scope.update_best_solution();
        return;
    }

    if bound_unassigned.is_empty() {
        tracing::info!("All elements already assigned, skipping construction");
        phase_scope.calculate_score();
        phase_scope.update_best_solution();
        return;
    }

    let Some(elements) = order_for_phase(
        source_index.entries(bound_unassigned),
        phase_scope,
        control_policy,
        |solution, element| access.construction_order_key(solution, element),
    ) else {
        return;
    };

    let mut entity_idx = 0;
    let mut pending = Pending::new(elements.into_iter());
    while let Some(source) = pending.next() {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }

        let solution = phase_scope.score_director().working_solution();
        let descriptor_index = access.descriptor_index();
        let (target_entity, advance_round_robin) =
            match access.owner_restriction(solution, n_entities, source_index.element(source)) {
                OwnerRestriction::Unrestricted => {
                    let mut target = None;
                    for offset in 0..n_entities {
                        if offset != 0
                            && offset
                                .is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL)
                            && control_policy
                                .should_terminate_construction(phase_scope.solver_scope_mut())
                        {
                            break;
                        }
                        let owner = (entity_idx + offset) % n_entities;
                        if !crate::pinning::entity_is_pinned(
                            phase_scope.score_director(),
                            descriptor_index,
                            owner,
                        ) {
                            target = Some(owner);
                            break;
                        }
                    }
                    let Some(owner) = target else {
                        break;
                    };
                    (owner, true)
                }
                OwnerRestriction::Fixed(owner_idx)
                    if !crate::pinning::entity_is_pinned(
                        phase_scope.score_director(),
                        descriptor_index,
                        owner_idx,
                    ) =>
                {
                    (owner_idx, false)
                }
                OwnerRestriction::Fixed(_) | OwnerRestriction::Invalid => {
                    pending.defer(source);
                    continue;
                }
            };

        let trace_token = phase_scope.record_candidate_operation(
            CandidateTraceSource::ListRoundRobinConstruction,
            None,
            source,
            Some(CandidateTraceConstructionTarget {
                descriptor_index,
                entity_index: target_entity,
            }),
            descriptor_index,
            "round_robin_list_assignment",
            [source as u64, target_entity as u64],
        );
        if let Some(token) = trace_token {
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
        }
        record_construction_candidate(
            phase_scope,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        );
        // Progress can cancel even the last candidate. Spending the final
        // move allowance, unlike cancellation, still permits this commit.
        if phase_scope.solver_scope().is_terminate_early() {
            phase_scope.solver_scope_mut().mark_cancelled();
            if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
            break;
        }
        if let Some(token) = trace_token {
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }

        let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
        step_scope.phase_scope_mut().record_move_accepted();
        step_scope.apply_committed_change(|sd| {
            sd.before_variable_changed(descriptor_index, target_entity);
            access.append_element(
                sd.working_solution_mut(),
                target_entity,
                source_index.take(source),
            );
            sd.after_variable_changed(descriptor_index, target_entity);
        });
        step_scope.phase_scope_mut().record_move_applied();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }

        let step_score = step_scope.calculate_score();
        step_scope.set_step_score(step_score);
        step_scope.complete();
        pending.committed();

        if advance_round_robin {
            entity_idx = (target_entity + 1) % n_entities;
        }
    }

    // A final blocked source can also end the loop without another poll.
    if phase_scope.solver_scope().is_terminate_early() {
        phase_scope.solver_scope_mut().mark_cancelled();
    }
    phase_scope.update_best_solution();
}
