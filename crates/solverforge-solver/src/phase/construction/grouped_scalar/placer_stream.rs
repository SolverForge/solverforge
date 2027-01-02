use solverforge_config::{ConstructionHeuristicType, ConstructionObligation};
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_stream::ScalarAssignmentMoveCursor;
use super::move_build::compound_move_for_prevalidated_group_candidate;
use super::placement::{assignment_group_slot, principal_assignment_edit};
use super::placer_resume::{
    completed_assignment_slots, AssignmentProbe, PlacementPools, ResumableAssignment,
};
use crate::builder::context::{ScalarAssignmentBinding, ScalarCandidate, ScalarGroupBinding};
use crate::heuristic::r#move::CompoundScalarMove;
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor,
};
use crate::heuristic::selector::EntityReference;
use crate::phase::construction::{
    ConstructionGroupSlotId, ConstructionSlotId, ConstructionTarget, Placement,
};
use solverforge_core::fast_hash::FastSet;

pub(super) struct CandidatePlacementSeed<S>
where
    S: PlanningSolution + 'static,
{
    pub(super) sequence: usize,
    pub(super) entity_ref: EntityReference,
    pub(super) candidates: Vec<ScalarCandidate<S>>,
    pub(super) group_slot: Option<ConstructionGroupSlotId>,
    pub(super) scalar_slots: Vec<ConstructionSlotId>,
    pub(super) keep_current_legal: bool,
    pub(super) entity_order_key: Option<i64>,
}

pub(crate) struct AssignmentPlacementGenerator<'a, S>
where
    S: PlanningSolution + 'static,
{
    pub(super) group_index: usize,
    pub(super) assignment: &'a ScalarAssignmentBinding<S>,
    pub(super) cursor: ScalarAssignmentMoveCursor<'a, S, true>,
    pub(super) pending: Option<CompoundScalarMove<'a, S>>,
    pub(super) options: ScalarAssignmentMoveOptions,
    pub(super) accepted: usize,
    /* Rows whose construction slots can be completed at the current solution
    revision: unknown (`None`) until the first placement scans every row,
    then the rows that scan found plus the rows placed since. A committed
    move advances the revision, which voids every earlier completion, so a
    change narrows the list to the placed row. */
    pub(super) completion_rows: Option<Vec<usize>>,
    pub(super) pools: PlacementPools<'a, S>,
}

#[allow(clippy::large_enum_variant)]
enum ScalarGroupCandidateSource<'a, S>
where
    S: PlanningSolution + 'static,
{
    Empty,
    /// Each seed transfers its candidates and borrows the shared declaration.
    Candidates {
        group: &'a ScalarGroupBinding<S>,
        candidates: std::vec::IntoIter<ScalarCandidate<S>>,
    },
    Assignment {
        generator: Box<AssignmentPlacementGenerator<'a, S>>,
        active_entity: usize,
        completed_slots: FastSet<ConstructionSlotId>,
        first: Option<(CompoundScalarMove<'a, S>, ConstructionTarget)>,
        touched: Vec<usize>,
    },
}

pub(crate) struct ScalarGroupCandidateCursor<'a, S>
where
    S: PlanningSolution + 'static,
{
    store: CandidateStore<S, CompoundScalarMove<'a, S>>,
    targets: Vec<ConstructionTarget>,
    source: ScalarGroupCandidateSource<'a, S>,
}

impl<'a, S> ScalarGroupCandidateCursor<'a, S>
where
    S: PlanningSolution + 'static,
{
    #[cfg(test)]
    pub(super) fn assert_borrows(&self, declaration: &ScalarGroupBinding<S>) {
        match &self.source {
            ScalarGroupCandidateSource::Candidates { group, .. } => {
                assert!(std::ptr::eq(*group, declaration));
            }
            ScalarGroupCandidateSource::Assignment { generator, .. } => {
                assert!(std::ptr::eq(
                    generator.assignment,
                    declaration.assignment().unwrap()
                ));
            }
            ScalarGroupCandidateSource::Empty => panic!("expected a live placement"),
        }
    }

    pub(super) fn empty() -> Self {
        Self {
            store: CandidateStore::new(),
            targets: Vec::new(),
            source: ScalarGroupCandidateSource::Empty,
        }
    }

    fn candidates(group: &'a ScalarGroupBinding<S>, candidates: Vec<ScalarCandidate<S>>) -> Self {
        Self {
            store: CandidateStore::with_capacity(candidates.len()),
            targets: Vec::new(),
            source: ScalarGroupCandidateSource::Candidates {
                group,
                candidates: candidates.into_iter(),
            },
        }
    }

    fn assignment(
        mut generator: Box<AssignmentPlacementGenerator<'a, S>>,
        active_entity: usize,
        completed_slots: FastSet<ConstructionSlotId>,
        first: (CompoundScalarMove<'a, S>, ConstructionTarget),
    ) -> Self {
        let store = std::mem::take(&mut generator.pools.store);
        let targets = std::mem::take(&mut generator.pools.targets);
        let mut touched = std::mem::take(&mut generator.pools.touched);
        touched.extend(first.0.edits().iter().map(|edit| edit.entity_index));
        Self {
            store,
            targets,
            source: ScalarGroupCandidateSource::Assignment {
                generator,
                active_entity,
                completed_slots,
                first: Some(first),
                touched,
            },
        }
    }

    /* Hands an assignment placement's generator back for the next
    placement, with this cursor's buffers emptied into its pools; other
    sources keep nothing. */
    pub(super) fn into_resumable(self) -> Option<ResumableAssignment<'a, S>> {
        let Self {
            mut store,
            mut targets,
            source,
        } = self;
        match source {
            ScalarGroupCandidateSource::Assignment {
                mut generator,
                active_entity,
                mut completed_slots,
                touched,
                ..
            } => {
                store.reset();
                targets.clear();
                completed_slots.clear();
                generator.pools.store = store;
                generator.pools.targets = targets;
                generator.pools.completed = completed_slots;
                Some(ResumableAssignment::new(generator, active_entity, touched))
            }
            _ => None,
        }
    }

    pub(super) fn construction_target(
        &self,
        candidate_id: CandidateId,
    ) -> Option<&ConstructionTarget> {
        self.targets.get(candidate_id.index())
    }
}

impl<'a, S> MoveCursor<S, CompoundScalarMove<'a, S>> for ScalarGroupCandidateCursor<'a, S>
where
    S: PlanningSolution + 'static,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.next_candidate_with_control(solution, &mut || false)
    }

    fn next_candidate_with_control<ShouldStop>(
        &mut self,
        solution: &S,
        should_stop: &mut ShouldStop,
    ) -> Option<CandidateId>
    where
        ShouldStop: FnMut() -> bool,
    {
        if should_stop() {
            return None;
        }
        let (mov, target) = match &mut self.source {
            ScalarGroupCandidateSource::Empty => return None,
            ScalarGroupCandidateSource::Candidates { group, candidates } => {
                let candidate = candidates.next()?;
                let order_key = candidate.construction_value_order_key();
                let mov = compound_move_for_prevalidated_group_candidate(group, &candidate)
                    .with_construction_value_order_key(order_key);
                (mov, None)
            }
            ScalarGroupCandidateSource::Assignment {
                generator,
                active_entity,
                completed_slots,
                first,
                touched,
            } => {
                let (mov, target) = if let Some(first) = first.take() {
                    first
                } else {
                    let (entity_index, mov, target) = next_assignment_candidate(
                        generator,
                        solution,
                        completed_slots,
                        should_stop,
                    )?;
                    if entity_index != *active_entity {
                        generator.pending = Some(mov);
                        return None;
                    }
                    touched.extend(mov.edits().iter().map(|edit| edit.entity_index));
                    (mov, target)
                };
                generator.accepted += 1;
                (mov, Some(target))
            }
        };

        let candidate_id = self.store.push(mov);
        if let Some(target) = target {
            debug_assert_eq!(self.targets.len(), candidate_id.index());
            self.targets.push(target);
        }
        Some(candidate_id)
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, CompoundScalarMove<'a, S>>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> CompoundScalarMove<'a, S> {
        self.store.take_candidate(id)
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}

pub(super) fn next_candidate_placement<'a, S, IsCompleted, ShouldStop>(
    group: &'a ScalarGroupBinding<S>,
    seeds: &mut std::vec::IntoIter<CandidatePlacementSeed<S>>,
    is_completed: &mut IsCompleted,
    should_stop: &mut ShouldStop,
) -> Option<Placement<S, CompoundScalarMove<'a, S>, ScalarGroupCandidateCursor<'a, S>>>
where
    S: PlanningSolution + 'static,
    IsCompleted:
        FnMut(&Placement<S, CompoundScalarMove<'a, S>, ScalarGroupCandidateCursor<'a, S>>) -> bool,
    ShouldStop: FnMut() -> bool,
{
    while !should_stop() {
        let seed = seeds.next()?;
        let placement = Placement::new(
            seed.entity_ref,
            // The seeds iterator moves each seed out; its prevalidated
            // candidate list transfers by ownership, no handout copy.
            ScalarGroupCandidateCursor::candidates(group, seed.candidates),
        )
        .with_scalar_slots(seed.scalar_slots)
        .with_keep_current_legal(seed.keep_current_legal);
        let placement = match seed.group_slot {
            Some(slot) => placement.with_group_slot(slot),
            None => placement,
        };
        if !is_completed(&placement) {
            return Some(placement);
        }
    }
    None
}

/* The next placement of an assignment generator. A generator that runs
dry hands its required flags to `retained` for the construction's next
fresh generator. */
pub(super) fn next_assignment_placement<'a, S, IsCompleted, ShouldStop>(
    mut generator: Box<AssignmentPlacementGenerator<'a, S>>,
    solution: &S,
    mut is_completed: IsCompleted,
    mut should_stop: ShouldStop,
    probe: &mut AssignmentProbe<'a, S>,
    retained: &mut Vec<bool>,
) -> Option<Placement<S, CompoundScalarMove<'a, S>, ScalarGroupCandidateCursor<'a, S>>>
where
    S: PlanningSolution + 'static,
    IsCompleted:
        FnMut(&Placement<S, CompoundScalarMove<'a, S>, ScalarGroupCandidateCursor<'a, S>>) -> bool,
    ShouldStop: FnMut() -> bool,
{
    if generator.accepted < generator.options.max_moves && !should_stop() {
        let Some(completed_slots) = completed_assignment_slots(
            &mut generator,
            solution,
            &mut is_completed,
            probe,
            &mut should_stop,
        ) else {
            *retained = generator.cursor.take_required_rows();
            return None;
        };
        if generator
            .cursor
            .exclude_completed_optional_entities(
                generator.assignment,
                solution,
                &completed_slots,
                &mut should_stop,
            )
            .is_none()
        {
            *retained = generator.cursor.take_required_rows();
            return None;
        }
        let Some((entity_index, mov, target)) =
            next_assignment_candidate(&mut generator, solution, &completed_slots, &mut should_stop)
        else {
            *retained = generator.cursor.take_required_rows();
            return None;
        };
        let group_slot = assignment_group_slot(generator.group_index, entity_index);
        let allows_unassigned = generator.assignment.target.allows_unassigned;
        let placement = Placement::new(
            EntityReference::new(generator.assignment.target.descriptor_index, entity_index),
            ScalarGroupCandidateCursor::assignment(
                generator,
                entity_index,
                completed_slots,
                (mov, target),
            ),
        )
        .with_group_slot(group_slot)
        .with_keep_current_legal(allows_unassigned)
        .with_candidate_target(ScalarGroupCandidateCursor::construction_target);
        if !is_completed(&placement) {
            return Some(placement);
        }
        return None;
    }
    *retained = generator.cursor.take_required_rows();
    None
}

fn next_assignment_candidate<'a, S, ShouldStop>(
    generator: &mut AssignmentPlacementGenerator<'a, S>,
    solution: &S,
    completed_slots: &FastSet<ConstructionSlotId>,
    should_stop: &mut ShouldStop,
) -> Option<(usize, CompoundScalarMove<'a, S>, ConstructionTarget)>
where
    S: PlanningSolution + 'static,
    ShouldStop: FnMut() -> bool,
{
    loop {
        if should_stop() {
            return None;
        }
        if generator.accepted >= generator.options.max_moves {
            return None;
        }
        let mov = if let Some(pending) = generator.pending.take() {
            pending
        } else {
            generator
                .cursor
                .next_move_with_control(generator.assignment, solution, should_stop)?
        };
        if mov.edits().iter().any(|edit| {
            completed_slots.contains(&ConstructionSlotId::new(
                generator.assignment.target().construction_binding_index(),
                edit.entity_index,
            ))
        }) {
            continue;
        }
        let snapshot = solution;
        if mov.edits().is_empty()
            || !mov
                .edits()
                .iter()
                .any(|edit| edit.current_value(snapshot) != edit.to_value)
        {
            continue;
        }
        let anchor = mov
            .edits()
            .iter()
            .find(|edit| edit.current_value(snapshot).is_none() && edit.to_value.is_some())
            .or_else(|| mov.edits().iter().find(|edit| edit.to_value.is_some()))
            .or_else(|| mov.edits().first())?;
        let entity_index = anchor.entity_index;
        let order_key = principal_assignment_edit(&mov, entity_index)
            .and_then(|principal| principal.to_value)
            .and_then(|value| {
                generator
                    .assignment
                    .value_order_key(snapshot, entity_index, value)
            });
        let mov = mov.with_construction_value_order_key(order_key);
        let group_slot = assignment_group_slot(generator.group_index, entity_index);
        let target = ConstructionTarget::new().with_group_slot(group_slot);
        return Some((entity_index, mov, target));
    }
}

pub(super) fn assignment_placement_move_limit(
    heuristic: ConstructionHeuristicType,
    construction_obligation: ConstructionObligation,
    required_only: bool,
    entity_count: usize,
    options: ScalarAssignmentMoveOptions,
) -> usize {
    if matches!(
        heuristic,
        ConstructionHeuristicType::FirstFit | ConstructionHeuristicType::FirstFitDecreasing
    ) && matches!(
        construction_obligation,
        ConstructionObligation::AssignWhenCandidateExists
    ) {
        if required_only && matches!(heuristic, ConstructionHeuristicType::FirstFit) {
            return options.max_moves.min(1);
        }
        if options.max_moves != usize::MAX {
            return options.max_moves;
        }
        return entity_count
            .saturating_mul(options.max_rematch_size)
            .clamp(256, 4096);
    }
    options.max_moves
}
