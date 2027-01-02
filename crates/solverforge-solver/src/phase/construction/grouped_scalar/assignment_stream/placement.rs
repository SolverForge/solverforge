//! Single-domain streams of required and optional construction.

use solverforge_core::fast_hash::FastSet;

use super::*;
use crate::phase::construction::ConstructionSlotId;

// Construction opens a single entity domain. Keep window and repair-family
// dispatch out of the generated placement loop for each control callback.
impl<S: PlanningSolution> ScalarAssignmentMoveCursor<'_, S, true> {
    pub(in crate::phase::construction::grouped_scalar) fn exclude_completed_optional_entities(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        completed: &FastSet<ConstructionSlotId>,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        if self.family_slots.len() != 1
            || self.family_slots[0].family != AssignmentMoveFamily::OptionalAssign
        {
            return Some(());
        }
        // Keep occupancy intact: completed rows can still block an assignment.
        // Exclude roots before generation so they cannot consume the move budget.
        let binding_index = group.target().construction_binding_index();
        self.family_slots[0].cursor = AssignmentFamilyCursor::optional_entity_values(
            group,
            solution,
            &self.state,
            self.options,
            |entity| completed.contains(&ConstructionSlotId::new(binding_index, entity)),
            stop,
        )?;
        Some(())
    }
    /* `retained` is the required-flag buffer of the construction's previous
    generator; a row that read as required there stays required here. */
    pub(crate) fn required(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
        retained: Vec<bool>,
    ) -> Self {
        Self::from_family_range_with_state(
            options,
            AssignmentMoveFamily::Required,
            AssignmentMoveFamily::Required,
            false,
            ScalarAssignmentState::retaining_required(group, solution, retained),
        )
    }

    pub(crate) fn optional_construction(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        options: ScalarAssignmentMoveOptions,
        retained: Vec<bool>,
    ) -> Self {
        Self::from_family_range_with_state(
            options,
            AssignmentMoveFamily::OptionalAssign,
            AssignmentMoveFamily::OptionalAssign,
            false,
            ScalarAssignmentState::retaining_required(group, solution, retained),
        )
    }

    /* Hands the required-flag buffer to the construction's next fresh
    generator when this one is done. */
    pub(in crate::phase::construction::grouped_scalar) fn take_required_rows(
        &mut self,
    ) -> Vec<bool> {
        self.state.take_required()
    }
}
