//! Construction units of a list with element groups, and their joint trials.
//!
//! A unit is a whole group (its unassigned members, in declared order) or a
//! single ungrouped element. A unit's owner restriction combines every
//! member's restriction; members already assigned pin the unit to their
//! owner, so a partly assigned group completes on that owner.

use std::time::Instant;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::ScoredListConstructionAccess;
use crate::builder::context::RuntimeListSourceIndex;
use crate::list_groups::{ListElementGroups, ListGroupPlacement};
use crate::list_placement::OwnerRestriction;
use crate::phase::construction::record_construction_candidate;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy, StepScope};
use crate::stats::{
    CandidateTraceConstructionTarget, CandidateTraceDisposition, CandidateTracePullToken,
    CandidateTraceSource,
};

/// Elements placed together by grouped construction.
pub(crate) struct ConstructionUnit {
    /// Unassigned members in declared order.
    pub(crate) members: SmallVec<[usize; 4]>,
    // Only already placed members have a fixed owner across commits.
    pub(crate) placed_owner: OwnerRestriction,
}

impl ConstructionUnit {
    pub(crate) fn take<E>(&self, source_index: &mut RuntimeListSourceIndex<E>) -> SmallVec<[E; 4]> {
        self.members
            .iter()
            .map(|&source| source_index.take(source))
            .collect()
    }

    /// Return every uncommitted member in trial order, including on interruption.
    pub(crate) fn put<E>(
        &self,
        source_index: &mut RuntimeListSourceIndex<E>,
        elements: SmallVec<[E; 4]>,
    ) {
        assert_eq!(self.members.len(), elements.len());
        for (&source, element) in self.members.iter().zip(elements) {
            source_index.put(source, element);
        }
    }
}

/// Splits `ordered` unassigned elements into units, each unit at the place
/// of its first member in `ordered`.
pub(crate) fn construction_units<E>(
    source_index: &RuntimeListSourceIndex<E>,
    ordered: &[usize],
    groups: &ListElementGroups,
    placement: &ListGroupPlacement,
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<ConstructionUnit>> {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    if ordered.is_empty() {
        return Some(Vec::new());
    }

    enum PendingSource {
        Absent,
        Single,
        Group(usize),
    }
    let mut remaining = 0;
    let mut check = || {
        if remaining == 0 {
            if stopped() {
                return None;
            }
            remaining = GENERATION_POLL_INTERVAL;
        }
        remaining -= 1;
        Some(())
    };
    let mut pending = Vec::with_capacity(source_index.source_count());
    for _ in 0..source_index.source_count() {
        check()?;
        pending.push(PendingSource::Absent);
    }
    for &source in ordered {
        check()?;
        pending[source] = PendingSource::Single;
    }
    for group in 0..groups.group_count() {
        for &key in groups.members(group) {
            check()?;
            if let Some(source) = source_index.source_index_for_key(key) {
                if matches!(pending[source], PendingSource::Single) {
                    pending[source] = PendingSource::Group(group);
                }
            }
        }
    }
    let mut units = Vec::new();
    for &source in ordered {
        check()?;
        let group = match pending[source] {
            PendingSource::Absent => continue,
            PendingSource::Single => {
                units.push(ConstructionUnit {
                    members: smallvec::smallvec![source],
                    placed_owner: OwnerRestriction::Unrestricted,
                });
                continue;
            }
            PendingSource::Group(group) => group,
        };
        let mut members = SmallVec::new();
        let mut restriction = OwnerRestriction::Unrestricted;
        for (member, &key) in groups.members(group).iter().enumerate() {
            check()?;
            if let Some(source) = source_index
                .source_index_for_key(key)
                .filter(|&source| matches!(pending[source], PendingSource::Group(_)))
            {
                // Groups are disjoint. Retiring all members also suppresses later emissions.
                pending[source] = PendingSource::Absent;
                members.push(source);
            } else if let Some((owner, _)) = placement.member_position(groups, group, member) {
                restriction = restriction.and(OwnerRestriction::Fixed(owner));
            }
        }
        units.push(ConstructionUnit {
            members,
            placed_owner: restriction,
        });
    }
    Some(units)
}

// A completed last trial may still win at the exact count limit. Only
// cancellation and elapsed time interrupt a carry between scored placements.
pub(super) fn continue_enumeration<S, D, B>(
    phase: &mut PhaseScope<'_, '_, S, D, B>,
    policy: StepControlPolicy,
    scans: &mut usize,
) -> bool
where
    S: PlanningSolution,
    D: Director<S>,
    B: ProgressCallback<S>,
{
    *scans += 1;
    if !scans.is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL) {
        return true;
    }
    let scope = phase.solver_scope();
    if scope.is_terminate_early() || scope.remaining_time().is_some_and(|t| t.is_zero()) {
        policy.should_terminate_construction(phase.solver_scope_mut());
        return false;
    }
    true
}

/// A fixed unit needs only its own list length, even on a large fleet.
pub(crate) struct UnitOwners {
    pub(crate) rows: SmallVec<[usize; 16]>,
    lengths: SmallVec<[usize; 16]>,
    start: usize,
}

impl UnitOwners {
    pub(crate) fn list_len(&self, owner: usize) -> usize {
        self.lengths[owner - self.start]
    }
}

pub(crate) fn unit_owners<S, A, D, BestCb>(
    access: &A,
    unit: &ConstructionUnit,
    source_index: &RuntimeListSourceIndex<A::Element>,
    phase_scope: &PhaseScope<'_, '_, S, D, BestCb>,
) -> Option<UnitOwners>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let solution = phase_scope.score_director().working_solution();
    let entity_count = access.entity_count(solution);
    let mut unit_restriction = unit.placed_owner;
    let check = |index: usize| {
        if index != 0
            && index.is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL)
            && phase_scope.solver_scope().work_should_stop()
        {
            return None;
        }
        Some(())
    };
    for (index, &source) in unit.members.iter().enumerate() {
        check(index)?;
        unit_restriction = unit_restriction.and(access.owner_restriction(
            solution,
            entity_count,
            source_index.element(source),
        ));
    }
    let mut owners = UnitOwners {
        rows: SmallVec::new(),
        lengths: SmallVec::new(),
        start: 0,
    };
    for (index, entity) in unit_restriction.candidates(entity_count).enumerate() {
        check(index)?;
        if crate::pinning::entity_is_pinned(
            phase_scope.score_director(),
            access.descriptor_index(),
            entity,
        ) {
            if !owners.rows.is_empty() {
                owners.lengths.push(0);
            }
            continue;
        }
        if owners.rows.is_empty() {
            owners.start = entity;
        }
        owners.rows.push(entity);
        owners.lengths.push(access.list_len(solution, entity));
    }
    Some(owners)
}

/// Scores one joint placement of `members` and takes them back.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_group_trial<S, A, D, BestCb>(
    access: &A,
    members: &mut SmallVec<[A::Element; 4]>,
    first_source: usize,
    entity: usize,
    positions: &[usize],
    source: CandidateTraceSource,
    candidate_index: usize,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) -> Option<(S::Score, Option<CandidateTracePullToken>)>
where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let descriptor_index = access.descriptor_index();
    assert_eq!(members.len(), positions.len());
    let generation_started = Instant::now();
    let token = phase_scope.record_candidate_operation(
        source,
        None,
        candidate_index,
        Some(CandidateTraceConstructionTarget {
            descriptor_index,
            entity_index: entity,
        }),
        descriptor_index,
        "list_group_insertion_trial",
        [first_source as u64, entity as u64, positions[0] as u64],
    );
    let generation_duration = generation_started.elapsed();
    let evaluation_started = Instant::now();
    let score_state = phase_scope.score_director().snapshot_score_state();
    phase_scope
        .score_director_mut()
        .before_variable_changed(descriptor_index, entity);
    // Each swap moves a tail member into the consumed prefix. Once the
    // two ends meet, those members are in pop order. Undoing the same
    // swaps backwards restores even a partial trial in the original buffer.
    let mut inserted = 0usize;
    let complete = positions
        .chunks(crate::phase::control::GENERATION_POLL_INTERVAL)
        .all(|chunk| {
            let solution = phase_scope.score_director_mut().working_solution_mut();
            for &position in chunk {
                let slot = inserted.min(members.len() - 1);
                access.insert_element(solution, entity, position, members.swap_remove(slot));
                inserted += 1;
            }
            !phase_scope.solver_scope().work_should_stop()
        });
    // Never expose a partial group to shadow listeners or constraints.
    let score = if complete {
        phase_scope
            .score_director_mut()
            .after_variable_changed(descriptor_index, entity);
        let score = (!phase_scope.solver_scope().work_should_stop())
            .then(|| phase_scope.score_director_mut().calculate_score());
        phase_scope
            .score_director_mut()
            .before_variable_changed(descriptor_index, entity);
        score
    } else {
        None
    };
    let director = phase_scope.score_director_mut();
    for (index, &position) in positions[..inserted].iter().enumerate().rev() {
        let tail = members.len();
        members.push(
            access
                .remove_element(director.working_solution_mut(), entity, position)
                .expect("a group trial removes the members it inserted"),
        );
        if index < tail {
            members.swap(index, tail);
        }
    }
    director.after_variable_changed(descriptor_index, entity);
    director.restore_score_state(score_state);
    let Some(score) = score else {
        if let Some(token) = token {
            phase_scope.record_candidate_trace_disposition(
                token,
                CandidateTraceDisposition::InterruptedBeforeEvaluation,
            );
        }
        phase_scope
            .solver_scope_mut()
            .should_terminate_construction();
        return None;
    };
    phase_scope.record_score_calculation();
    if let Some(token) = token {
        phase_scope.record_candidate_trace_disposition(token, CandidateTraceDisposition::Evaluated);
    }
    record_construction_candidate(
        phase_scope,
        generation_duration,
        evaluation_started.elapsed(),
    );
    Some((score, token))
}

/// Keeps the trace token of the best trial so far and marks every other
/// trial ignored; ties keep the earlier trial.
pub(crate) fn keep_best_token<S, D, BestCb, Sc: Copy + Ord>(
    best: &mut Option<(Sc, Option<CandidateTracePullToken>)>,
    score: Sc,
    token: Option<CandidateTracePullToken>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let ignored = match best {
        Some((best_score, _)) if score <= *best_score => token,
        _ => best.replace((score, token)).and_then(|(_, token)| token),
    };
    if let Some(token) = ignored {
        phase_scope
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::ForagerIgnored);
    }
}

/// Commits a unit's members at `positions` of `entity` as one step.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_group<S, A, D, BestCb>(
    access: &A,
    members: SmallVec<[A::Element; 4]>,
    entity: usize,
    positions: &[usize],
    score: S::Score,
    token: Option<CandidateTracePullToken>,
    control_policy: StepControlPolicy,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
) where
    S: PlanningSolution,
    A: ScoredListConstructionAccess<S>,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let descriptor_index = access.descriptor_index();
    let mut step_scope = StepScope::new_with_control_policy(phase_scope, control_policy);
    step_scope.phase_scope_mut().record_move_accepted();
    if let Some(token) = token {
        step_scope
            .phase_scope_mut()
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::Selected);
    }
    step_scope.apply_committed_change(|director| {
        director.before_variable_changed(descriptor_index, entity);
        for (member, &position) in members.into_iter().zip(positions) {
            access.insert_element(director.working_solution_mut(), entity, position, member);
        }
        director.after_variable_changed(descriptor_index, entity);
    });
    step_scope.phase_scope_mut().record_move_applied();
    if let Some(token) = token {
        step_scope
            .phase_scope_mut()
            .record_candidate_trace_disposition(token, CandidateTraceDisposition::Applied);
    }
    step_scope.set_step_score(score);
    step_scope.complete();
}

#[cfg(test)]
mod tests;
