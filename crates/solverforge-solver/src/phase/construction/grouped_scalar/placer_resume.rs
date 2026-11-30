use solverforge_core::domain::PlanningSolution;
use solverforge_core::fast_hash::FastSet;

use super::placement::assignment_group_slot;
use super::placer_stream::{AssignmentPlacementGenerator, ScalarGroupCandidateCursor};
use crate::heuristic::r#move::CompoundScalarMove;
use crate::heuristic::selector::EntityReference;
use crate::phase::construction::{ConstructionSlotId, Placement};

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
    move instead of rebuilt from the whole solution. */
    pub(super) fn resume(self, solution: &S) -> AssignmentPlacementGenerator<S> {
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
        );
        generator.pending = None;
        generator.accepted = 0;
        match &mut generator.completion_rows {
            Some(rows) if !changed => rows.push(placed),
            rows => *rows = Some(vec![placed]),
        }
        generator
    }
}

pub(super) fn completed_assignment_slots<S, IsCompleted>(
    generator: &mut AssignmentPlacementGenerator<S>,
    solution: &S,
    is_completed: &mut IsCompleted,
) -> FastSet<ConstructionSlotId>
where
    S: PlanningSolution + 'static,
    IsCompleted: FnMut(&Placement<S, CompoundScalarMove<S>, ScalarGroupCandidateCursor<S>>) -> bool,
{
    let rows = generator.completion_rows.take().unwrap_or_else(|| {
        (0..generator.assignment.entity_count(solution))
            .filter(|entity_index| {
                assignment_slot_completed(generator, solution, *entity_index, is_completed)
            })
            .collect()
    });
    let completed = rows
        .iter()
        .copied()
        .filter(|entity_index| {
            assignment_slot_completed(generator, solution, *entity_index, is_completed)
        })
        .map(|entity_index| {
            ConstructionSlotId::new(
                generator.assignment.target().construction_binding_index(),
                entity_index,
            )
        })
        .collect();
    generator.completion_rows = Some(rows);
    completed
}

fn assignment_slot_completed<S, IsCompleted>(
    generator: &AssignmentPlacementGenerator<S>,
    solution: &S,
    entity_index: usize,
    is_completed: &mut IsCompleted,
) -> bool
where
    S: PlanningSolution + 'static,
    IsCompleted: FnMut(&Placement<S, CompoundScalarMove<S>, ScalarGroupCandidateCursor<S>>) -> bool,
{
    let slot_id = ConstructionSlotId::new(
        generator.assignment.target().construction_binding_index(),
        entity_index,
    );
    let mut placement = Placement::new(
        EntityReference::new(generator.assignment.target.descriptor_index, entity_index),
        ScalarGroupCandidateCursor::empty(),
    )
    .with_scalar_slots(vec![slot_id]);
    // Assignment decisions complete group slots, not scalar slots. Only
    // protect kept-unassigned roots here; assigned rows remain available as
    // blockers in a later required augmenting rematch.
    if generator
        .assignment
        .current_value(solution, entity_index)
        .is_none()
    {
        placement =
            placement.with_group_slot(assignment_group_slot(generator.group_index, entity_index));
    }
    is_completed(&placement)
}
