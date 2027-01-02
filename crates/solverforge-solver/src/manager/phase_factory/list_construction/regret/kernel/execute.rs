//! Main canonical regret-insertion loop.

use super::super::super::order::order_for_phase;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::evaluation::{apply_insertion, evaluate_regret};
use super::{regret_choice_is_better_with_downstream, RegretAccess, RegretEvaluation, RegretValue};
use crate::builder::context::RuntimeListSourceIndex;
use crate::scope::{PhaseScope, ProgressCallback, SolverScope, StepControlPolicy, StepScope};
use crate::stats::{CandidateTraceDisposition, CandidateTracePullToken};

use super::fallback::solve_oversized_owner_restricted;
use super::precedence::precedence_downstream_by_source;
use crate::phase::construction::run_construction_phase;

#[cfg(test)]
mod tests;

// Link zero is the head; link i + 1 follows source slot i. Retaining the
// incoming link of the winner lets us unlink it without disturbing ties.
pub(super) struct PendingOrder {
    sources: Vec<usize>,
    next: Vec<usize>,
}

impl PendingOrder {
    pub(super) fn new(sources: Vec<usize>) -> Self {
        let mut next = Vec::with_capacity(sources.capacity() + 1);
        next.push(0);
        Self { sources, next }
    }

    // Every tail points at the first unallocated slot, even after unlinking
    // the last entry. Appending makes that slot live without a second walk.
    pub(super) fn push(&mut self, source: usize) {
        self.sources.push(source);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.next[0] == self.sources.len()
    }

    pub(super) fn sweep(&mut self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut incoming = 0;
        std::iter::from_fn(move || {
            let slot = self.next[incoming];
            let &source = self.sources.get(slot)?;
            let link = incoming;
            incoming = slot + 1;
            // Initialize links in the first interruptible scoring sweep.
            if incoming == self.next.len() {
                self.next.push(incoming);
            }
            Some((link, source))
        })
    }

    pub(super) fn unlink(&mut self, incoming: usize) -> usize {
        let slot = self.next[incoming];
        self.next[incoming] = self.next[slot + 1];
        self.sources[slot]
    }
}

/// Runs the one canonical regret-insertion algorithm over a frozen source.
///
/// The caller must bind source identity before phase execution.  The kernel
/// retains source positions through every candidate, precedence, fallback,
/// and trace decision and never reconstructs candidates from payload equality.
pub(crate) fn run_regret<S, A, D, BestCb>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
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
            run_regret_in_phase(
                access,
                source_index,
                bound_unassigned,
                control_policy,
                phase_scope,
            );
        },
    );
}

fn run_regret_in_phase<S, A, D, BestCb>(
    access: &A,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    bound_unassigned: &[usize],
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let source_count = source_index.source_count();
    let entity_count = access.entity_count(phase_scope.score_director().working_solution());
    if entity_count == 0 || source_count == 0 {
        phase_scope.calculate_score();
        phase_scope.update_best_solution();
        return;
    }
    if bound_unassigned.is_empty() {
        tracing::info!("All elements already assigned, skipping regret insertion");
        phase_scope.calculate_score();
        phase_scope.update_best_solution();
        return;
    }

    let Some(unassigned) = order_for_phase(
        source_index.entries(bound_unassigned),
        phase_scope,
        control_policy,
        |solution, element| access.construction_order_key(solution, element),
    ) else {
        return;
    };

    if solve_oversized_owner_restricted(
        access,
        phase_scope,
        source_index,
        &unassigned,
        entity_count,
        control_policy,
    ) {
        phase_scope.update_best_solution();
        return;
    }

    let downstream_by_source = precedence_downstream_by_source(
        access,
        phase_scope.score_director().working_solution(),
        source_index,
        &unassigned,
        || phase_scope.solver_scope().work_should_stop(),
    );
    let mut pending = PendingOrder::new(unassigned);
    while !pending.is_empty() {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        let mut best_choice: Option<(
            RegretValue<S::Score>,
            usize,
            usize,
            usize,
            S::Score,
            usize,
            Option<CandidateTracePullToken>,
        )> = None;
        let mut interrupted = false;
        for (incoming, entry) in pending.sweep() {
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                interrupted = true;
                break;
            }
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
            let Some((regret, entity_index, position, score, trace_token)) = result else {
                continue;
            };
            let downstream = downstream_by_source
                .as_ref()
                .and_then(|values| values.get(entry))
                .copied()
                .unwrap_or(0);
            let better = match best_choice {
                None => true,
                Some((best_regret, _, _, _, best_score, best_downstream, _)) => {
                    regret_choice_is_better_with_downstream(
                        regret,
                        score,
                        downstream,
                        best_regret,
                        best_score,
                        best_downstream,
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
                    incoming,
                    entity_index,
                    position,
                    score,
                    downstream,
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
        let Some((_, incoming, entity_index, position, score, _, trace_token)) = best_choice else {
            tracing::warn!("No valid insertion found for remaining elements, stopping");
            break;
        };
        let element = source_index.take(pending.unlink(incoming));
        let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
        step_scope.phase_scope_mut().record_move_accepted();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        step_scope.apply_committed_change(|director| {
            apply_insertion(access, element, entity_index, position, director);
        });
        step_scope.phase_scope_mut().record_move_applied();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }
        step_scope.set_step_score(score);
        step_scope.complete();
    }
    phase_scope.update_best_solution();
}
