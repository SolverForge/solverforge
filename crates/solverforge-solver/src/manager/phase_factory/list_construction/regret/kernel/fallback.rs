//! Bounded owner-restricted fallback behavior for regret construction.

#[cfg(test)]
mod tests;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::super::super::order::Pending;
use super::evaluation::{apply_insertion, evaluate_regret};
use super::precedence::{solve_precedence_frontier_regret, zeroed_slots, PrecedenceOutcome};
use super::RegretEvaluation;
use super::{
    RegretAccess, OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET, OWNER_RESTRICTED_REGRET_TRIAL_BUDGET,
};
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_placement::OwnerRestriction;
use crate::phase::construction::record_construction_candidate;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy, StepScope};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTraceSource,
};

pub(super) fn solve_oversized_owner_restricted<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    entity_count: usize,
    control_policy: StepControlPolicy,
) -> bool
where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let Some(mut slots) = zeroed_slots(entity_count, || {
        control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
    }) else {
        return true;
    };
    for (index, &entry) in entries.iter().enumerate() {
        if index.is_multiple_of(GENERATION_POLL_INTERVAL)
            && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
        {
            return true;
        }
        let OwnerRestriction::Fixed(owner) = access.owner_restriction(
            phase_scope.score_director().working_solution(),
            entity_count,
            source_index.element(entry),
        ) else {
            return false;
        };
        let Some(bucket) = slots.get_mut(owner) else {
            return false;
        };
        *bucket += 1;
    }
    // Reuse the pending counts as initial insertion widths for the frontier.
    // Each existing element adds one position per trial of each pending row.
    let mut regret_trials = 0usize;
    let mut best_trials = 0usize;
    for (owner, bucket) in slots.iter_mut().enumerate() {
        if owner.is_multiple_of(GENERATION_POLL_INTERVAL)
            && control_policy.should_terminate_construction(phase_scope.solver_scope_mut())
        {
            return true;
        }
        let pending = *bucket;
        if pending == 0 {
            continue;
        }
        let existing = access.list_len(phase_scope.score_director().working_solution(), owner);
        *bucket = existing.saturating_add(1);
        let pairs = pending.saturating_mul(pending.saturating_add(1)) / 2;
        let empty_trials = pairs.saturating_mul(pending.saturating_add(2)) / 3;
        regret_trials = regret_trials
            .saturating_add(empty_trials)
            .saturating_add(pairs.saturating_mul(existing));
        best_trials = best_trials
            .saturating_add(pairs)
            .saturating_add(pending.saturating_mul(existing));
    }
    if regret_trials <= OWNER_RESTRICTED_REGRET_TRIAL_BUDGET {
        return false;
    }
    match solve_precedence_frontier_regret(
        access,
        phase_scope,
        source_index,
        entries,
        slots,
        control_policy,
    ) {
        PrecedenceOutcome::Handled => {
            if phase_scope.solver_scope().is_terminate_early() {
                phase_scope.solver_scope_mut().mark_cancelled();
            }
            return true;
        }
        PrecedenceOutcome::Unsupported => {
            // A read-only graph scan can also stop for cancellation or a limit.
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                return true;
            }
        }
    }
    let append =
        best_trials.saturating_mul(entries.len()) > OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET;
    let mut pending = Pending::new(entries.iter().copied());
    while let Some(entry) = pending.next() {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        if append {
            let Some(owner) = append_owner(
                access,
                phase_scope,
                entity_count,
                source_index.element(entry),
            ) else {
                pending.defer(entry);
                continue;
            };
            append_entry(
                access,
                phase_scope,
                source_index,
                entry,
                owner,
                control_policy,
            );
            pending.committed();
            continue;
        }
        let (owner, position, score, trace_token) = match evaluate_regret(
            access,
            entry,
            source_index,
            entity_count,
            control_policy,
            phase_scope,
        ) {
            RegretEvaluation::Interrupted => break,
            RegretEvaluation::Complete(None) => {
                pending.defer(entry);
                continue;
            }
            RegretEvaluation::Complete(Some((_, owner, position, score, token))) => {
                (owner, position, score, token)
            }
        };
        let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
        step_scope.phase_scope_mut().record_move_accepted();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        step_scope.apply_committed_change(|director| {
            apply_insertion(access, source_index.take(entry), owner, position, director);
        });
        step_scope.phase_scope_mut().record_move_applied();
        if let Some(token) = trace_token {
            step_scope
                .phase_scope_mut()
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
        }
        step_scope.set_step_score(score);
        step_scope.complete();
        pending.committed();
    }
    // A blocked final owner or a cancellation during the last commit has no next poll.
    if phase_scope.solver_scope().is_terminate_early() {
        phase_scope.solver_scope_mut().mark_cancelled();
    }
    true
}

pub(super) fn append_owner<
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
>(
    access: &A,
    phase: &PhaseScope<'_, '_, S, D, BestCb>,
    entity_count: usize,
    element: &A::Element,
) -> Option<usize> {
    let director = phase.score_director();
    let restriction = access.owner_restriction(director.working_solution(), entity_count, element);
    for (offset, owner) in restriction.candidates(entity_count).enumerate() {
        if offset != 0
            && offset.is_multiple_of(GENERATION_POLL_INTERVAL)
            && phase.solver_scope().work_should_stop()
        {
            return None;
        }
        if !crate::pinning::entity_is_pinned(director, access.descriptor_index(), owner) {
            return Some(owner);
        }
    }
    None
}

pub(super) fn append_entry<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entry: usize,
    owner: usize,
    control_policy: StepControlPolicy,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let descriptor_index = access.descriptor_index();
    let insertion_position =
        access.list_len(phase_scope.score_director().working_solution(), owner);
    // Live owner and length hooks run after the last poll. Stop before opening
    // a trace or taking the source; an append has no speculative trial to undo.
    if phase_scope.solver_scope().is_terminate_early() {
        phase_scope.solver_scope_mut().mark_cancelled();
        return;
    }
    let trace_token = phase_scope.record_candidate_operation(
        CandidateTraceSource::ListRegretOwnerAppend,
        None,
        insertion_position,
        Some(CandidateTraceConstructionTarget {
            descriptor_index,
            entity_index: owner,
        }),
        descriptor_index,
        "list_owner_ordered_append",
        [entry as u64, owner as u64, insertion_position as u64],
    );
    if let Some(token) = trace_token {
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
    }
    record_construction_candidate(
        phase_scope,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    );
    // Reporting progress can cancel the solve after the owner check.
    if phase_scope.solver_scope().is_terminate_early() {
        phase_scope.solver_scope_mut().mark_cancelled();
        if let Some(token) = trace_token {
            phase_scope.record_candidate_trace_disposition(
                token,
                CandidateTraceDisposition::ForagerIgnored,
            );
        }
        return;
    }
    if let Some(token) = trace_token {
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
    }
    let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
    step_scope.phase_scope_mut().record_move_accepted();
    step_scope.apply_committed_change(|director| {
        apply_insertion(
            access,
            source_index.take(entry),
            owner,
            insertion_position,
            director,
        );
    });
    step_scope.phase_scope_mut().record_move_applied();
    if let Some(token) = trace_token {
        step_scope
            .phase_scope_mut()
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
    }
    let score = step_scope.calculate_score();
    step_scope.set_step_score(score);
    step_scope.complete();
}
