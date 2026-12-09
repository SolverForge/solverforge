use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastSet;

use super::assignment_stream::ResumeScratch;
use super::placement::assignment_group_slot;
use super::placer_stream::{AssignmentPlacementGenerator, ScalarGroupCandidateCursor};
use crate::heuristic::r#move::CompoundScalarMove;
use crate::heuristic::selector::move_selector::CandidateStore;
use crate::heuristic::selector::EntityReference;
use crate::phase::construction::{ConstructionSlotId, ConstructionTarget, Placement};

pub(crate) type AssignmentProbe<S> =
    Placement<S, CompoundScalarMove<S>, ScalarGroupCandidateCursor<S>>;

/* Buffers an assignment placement fills and the next placement refills:
the candidate store and targets of its candidate cursor, the rows its
candidates name, its completed slots and the resume scratch. They travel
with the generator from placement to placement, so a placement allocates
nothing once they have grown. */
pub(crate) struct PlacementPools<S>
where
    S: PlanningSolution + 'static,
{
    pub(super) store: CandidateStore<S, CompoundScalarMove<S>>,
    pub(super) targets: Vec<ConstructionTarget>,
    pub(super) touched: Vec<usize>,
    pub(super) completed: FastSet<ConstructionSlotId>,
    pub(super) resume: ResumeScratch,
}

impl<S> Default for PlacementPools<S>
where
    S: PlanningSolution + 'static,
{
    fn default() -> Self {
        Self {
            store: CandidateStore::new(),
            targets: Vec::new(),
            touched: Vec::new(),
            completed: FastSet::default(),
            resume: ResumeScratch::default(),
        }
    }
}

/* A finished assignment placement handed back to the placer cursor: the
generator, the row it placed and every row its candidates' edits named. */
pub(crate) struct ResumableAssignment<S>
where
    S: PlanningSolution + 'static,
{
    generator: AssignmentPlacementGenerator<S>,
    placed: usize,
    touched: Vec<usize>,
}

impl<S> ResumableAssignment<S>
where
    S: PlanningSolution + 'static,
{
    pub(super) fn new(
        generator: AssignmentPlacementGenerator<S>,
        placed: usize,
        touched: Vec<usize>,
    ) -> Self {
        Self {
            generator,
            placed,
            touched,
        }
    }

    /* The generator for the next placement, carried over the committed
    move instead of rebuilt from the whole solution. Every row the move
    touched while required is marked in `retained`, which seeds the next
    fresh generator of this construction. */
    pub(super) fn resume(
        self,
        solution: &S,
        retained: &mut Vec<bool>,
    ) -> AssignmentPlacementGenerator<S> {
        let Self {
            mut generator,
            placed,
            mut touched,
        } = self;
        touched.sort_unstable();
        touched.dedup();
        let changed = generator.cursor.resume_after_placement(
            &generator.assignment,
            solution,
            &touched,
            placed,
            &mut generator.pools.resume,
        );
        let required = generator.cursor.required_rows();
        for &entity in &touched {
            if required.get(entity).copied().unwrap_or(false) {
                if retained.len() <= entity {
                    retained.resize(entity + 1, false);
                }
                retained[entity] = true;
            }
        }
        touched.clear();
        generator.pools.touched = touched;
        generator.pending = None;
        generator.accepted = 0;
        if let Some(rows) = &mut generator.completion_rows {
            if changed {
                rows.clear();
            }
            rows.push(placed);
        }
        generator
    }
}

/* The construction slots of this group completed at the current revision,
probed through the reusable `probe` placement. */
pub(super) fn completed_assignment_slots<S, IsCompleted>(
    generator: &mut AssignmentPlacementGenerator<S>,
    solution: &S,
    is_completed: &mut IsCompleted,
    probe: &mut AssignmentProbe<S>,
) -> FastSet<ConstructionSlotId>
where
    S: PlanningSolution + 'static,
    IsCompleted: FnMut(&AssignmentProbe<S>) -> bool,
{
    let rows = generator.completion_rows.take().unwrap_or_else(|| {
        (0..generator.assignment.entity_count(solution))
            .filter(|entity_index| {
                assignment_slot_completed(generator, solution, *entity_index, is_completed, probe)
            })
            .collect()
    });
    let mut completed = std::mem::take(&mut generator.pools.completed);
    completed.clear();
    let binding_index = generator.assignment.target().construction_binding_index();
    for entity_index in rows.iter().copied() {
        if assignment_slot_completed(generator, solution, entity_index, is_completed, probe) {
            completed.insert(ConstructionSlotId::new(binding_index, entity_index));
        }
    }
    generator.completion_rows = Some(rows);
    completed
}

fn assignment_slot_completed<S, IsCompleted>(
    generator: &AssignmentPlacementGenerator<S>,
    solution: &S,
    entity_index: usize,
    is_completed: &mut IsCompleted,
    probe: &mut AssignmentProbe<S>,
) -> bool
where
    S: PlanningSolution + 'static,
    IsCompleted: FnMut(&AssignmentProbe<S>) -> bool,
{
    let slot_id = ConstructionSlotId::new(
        generator.assignment.target().construction_binding_index(),
        entity_index,
    );
    // Assignment decisions complete group slots, not scalar slots. Only
    // protect kept-unassigned roots here; assigned rows remain available as
    // blockers in a later required augmenting rematch.
    let group_slot = generator
        .assignment
        .current_value(solution, entity_index)
        .is_none()
        .then(|| assignment_group_slot(generator.group_index, entity_index));
    probe.retarget(
        EntityReference::new(generator.assignment.target.descriptor_index, entity_index),
        slot_id,
        group_slot,
    );
    is_completed(probe)
}
