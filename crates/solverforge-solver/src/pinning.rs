use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::Move;

/// Whether an entity is pinned, read from the concrete solution. Models
/// without pinnable entity types compile this to `false`.
#[inline]
pub(crate) fn entity_is_pinned<S: PlanningSolution, D: Director<S>>(
    director: &D,
    descriptor_index: usize,
    entity_index: usize,
) -> bool {
    S::HAS_PINNED_ENTITIES
        && director
            .working_solution()
            .is_entity_pinned(descriptor_index, entity_index)
}

#[inline]
pub(crate) fn move_changes_pinned<S: PlanningSolution, D: Director<S>, M: Move<S>>(
    mov: &M,
    director: &D,
) -> bool {
    if !S::HAS_PINNED_ENTITIES {
        return false;
    }
    let mut pinned = false;
    mov.for_each_affected_entity(&mut |entity| {
        if !pinned {
            pinned = entity_is_pinned(director, entity.descriptor_index, entity.entity_index);
        }
    });
    pinned
}
