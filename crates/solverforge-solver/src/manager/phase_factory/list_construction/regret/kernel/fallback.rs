//! Bounded owner-restricted fallback behavior for regret construction.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::evaluation::{apply_insertion, eval_insertion, record_insertion_trial};
use super::precedence::{solve_precedence_frontier_regret, PrecedenceOutcome};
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
    let mut slots = vec![0usize; entity_count];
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
        PrecedenceOutcome::Handled => return true,
        PrecedenceOutcome::Append(order) => {
            apply_owner_ordered_append(
                access,
                phase_scope,
                source_index,
                entries,
                &order,
                control_policy,
            );
            return true;
        }
        PrecedenceOutcome::Unsupported => {
            // A read-only graph scan can also stop for cancellation or a limit.
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                return true;
            }
        }
    }
    let estimated_work = best_trials.saturating_mul(entries.len());
    if estimated_work <= OWNER_RESTRICTED_BEST_INSERTION_WORK_BUDGET {
        solve_owner_ordered_best_insertion(
            access,
            phase_scope,
            source_index,
            entries,
            entity_count,
            control_policy,
        );
    } else {
        solve_owner_ordered_append(
            access,
            phase_scope,
            source_index,
            entries,
            entity_count,
            control_policy,
        );
    }
    true
}

fn solve_owner_ordered_append<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    entity_count: usize,
    control_policy: StepControlPolicy,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let mut order = Vec::with_capacity(entries.len());
    for (entry_position, &entry) in entries.iter().enumerate() {
        let restriction = access.owner_restriction(
            phase_scope.score_director().working_solution(),
            entity_count,
            source_index.element(entry),
        );
        let OwnerRestriction::Fixed(owner) = restriction else {
            tracing::warn!("No valid owner found for owner-restricted regret fallback element");
            continue;
        };
        if owner >= entity_count {
            tracing::warn!("No valid owner found for owner-restricted regret fallback element");
            continue;
        }
        order.push((entry_position, owner));
    }
    apply_owner_ordered_append(
        access,
        phase_scope,
        source_index,
        entries,
        &order,
        control_policy,
    );
}

fn apply_owner_ordered_append<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    order: &[(usize, usize)],
    control_policy: StepControlPolicy,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let descriptor_index = access.descriptor_index();
    for &(entry_position, owner) in order {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        if crate::pinning::entity_is_pinned(phase_scope.score_director(), descriptor_index, owner) {
            continue;
        }
        let entry = entries[entry_position];
        let insertion_position =
            access.list_len(phase_scope.score_director().working_solution(), owner);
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
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
            phase_scope
                .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
        }
        record_construction_candidate(
            phase_scope,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        );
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
}

fn solve_owner_ordered_best_insertion<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    entity_count: usize,
    control_policy: StepControlPolicy,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let mut order = Vec::with_capacity(entries.len());
    for (entry_position, &entry) in entries.iter().enumerate() {
        let OwnerRestriction::Fixed(owner) = access.owner_restriction(
            phase_scope.score_director().working_solution(),
            entity_count,
            source_index.element(entry),
        ) else {
            tracing::warn!("No valid owner found for owner-restricted regret fallback element");
            continue;
        };
        if owner >= entity_count {
            tracing::warn!("No valid owner found for owner-restricted regret fallback element");
            continue;
        }
        order.push((entry_position, owner));
    }
    apply_owner_ordered_best_insertion(
        access,
        phase_scope,
        source_index,
        entries,
        &order,
        control_policy,
    );
}

fn apply_owner_ordered_best_insertion<S, A, D, BestCb>(
    access: &A,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    source_index: &mut RuntimeListSourceIndex<A::Element>,
    entries: &[usize],
    order: &[(usize, usize)],
    control_policy: StepControlPolicy,
) where
    S: PlanningSolution,
    A: RegretAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    'entries: for &(entry_position, owner) in order {
        if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
            break;
        }
        if crate::pinning::entity_is_pinned(
            phase_scope.score_director(),
            access.descriptor_index(),
            owner,
        ) {
            continue;
        }
        let entry = entries[entry_position];
        let len = access.list_len(phase_scope.score_director().working_solution(), owner);
        let mut best = None;
        for position in 0..=len {
            if control_policy.should_terminate_construction(phase_scope.solver_scope_mut()) {
                if let Some((_, _, Some(token))) = best.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                break 'entries;
            }
            let trace_token = record_insertion_trial(
                access,
                phase_scope,
                CandidateTraceSource::ListRegretInsertionTrial,
                position,
                entry,
                owner,
                position,
            );
            let score = eval_insertion(access, source_index, entry, owner, position, phase_scope);
            if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::Evaluated,
                );
            }
            if best.is_none_or(|(_, best_score, _)| score > best_score) {
                if let Some((_, _, Some(token))) = best.take() {
                    phase_scope.record_candidate_trace_disposition(
                        token,
                        CandidateTraceDisposition::ForagerIgnored,
                    );
                }
                best = Some((position, score, trace_token));
            } else if let Some(token) = trace_token {
                phase_scope.record_candidate_trace_disposition(
                    token,
                    CandidateTraceDisposition::ForagerIgnored,
                );
            }
        }
        let Some((position, score, trace_token)) = best else {
            tracing::warn!("No valid owner-restricted insertion found for regret fallback element");
            continue;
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
    }
}
