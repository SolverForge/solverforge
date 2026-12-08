//! Whether a ruin-and-recreate application only reversed whole lists.

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use super::group_ruin::GroupRuinPlan;
use super::ruin::{final_positions_after_ordered_insertions, removed_source_entry, RuinUndo};
use super::{ListRuinAccess, RuinSources};

/// Whether the list ruin that returned `placements` put every removed
/// element back into the list it came from so that each list it touched now
/// holds its previous elements in reverse order. Read after the move.
pub(crate) fn ruin_left_lists_reversed<S, A, D>(
    access: &A,
    sources: &RuinSources,
    placements: &RuinUndo,
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    placements_mirror_sources(
        placements,
        |removed_index| removed_source_entry(sources, removed_index),
        |entity| access.list_len(score_director.working_solution(), entity),
    )
}

/// [`ruin_left_lists_reversed`] for a group ruin.
pub(crate) fn group_ruin_left_lists_reversed<S, A, D>(
    access: &A,
    plan: &GroupRuinPlan,
    placements: &RuinUndo,
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    A: ListRuinAccess<S>,
    D: Director<S>,
{
    placements_mirror_sources(
        placements,
        |removed_index| plan.removed.get(removed_index).copied(),
        |entity| access.list_len(score_director.working_solution(), entity),
    )
}

/// Whether every placement, `(entity, insert position, removed index)` in
/// insertion order, ends in the list `source` says its element came from, at
/// the mirror of its original position, and each such list kept at most one
/// element in place. The kept element then sits in the one free position,
/// which is the mirror of its own, so the whole list is reversed. `list_len`
/// reads a list's length after the move, which recreate left unchanged.
fn placements_mirror_sources(
    placements: &RuinUndo,
    source: impl Fn(usize) -> Option<(usize, usize)>,
    list_len: impl Fn(usize) -> usize,
) -> bool {
    if placements.is_empty() {
        return false;
    }
    let mut placed_per_list = SmallVec::<[(usize, usize); 8]>::new();
    let final_positions = final_positions_after_ordered_insertions(placements);
    for (&(entity, _, removed_index), position) in placements.iter().zip(final_positions) {
        let Some((source_entity, original_position)) = source(removed_index) else {
            return false;
        };
        let len = list_len(entity);
        if source_entity != entity
            || len < 2
            || original_position >= len
            || position != len - 1 - original_position
        {
            return false;
        }
        match placed_per_list.iter_mut().find(|(list, _)| *list == entity) {
            Some((_, placed)) => *placed += 1,
            None => placed_per_list.push((entity, 1)),
        }
    }
    placed_per_list
        .iter()
        .all(|&(entity, placed)| placed + 1 >= list_len(entity))
}
