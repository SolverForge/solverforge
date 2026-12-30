//! What a compiled list move's application did to the working solution.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::list_kernel::{
    group_ruin_left_lists_reversed, group_ruin_left_solution_unchanged, reverse_left_list_reversed,
    ruin_left_lists_reversed, ruin_left_solution_unchanged,
};

use super::move_access::MoveAccessRef;
use super::recipe::RuntimeListMoveUndo;
use super::spec::RuntimeListRecipe;

/// Whether the application of `recipe` that returned `undo` left the
/// solution as it was.
pub(super) fn recipe_left_solution_unchanged<S, V, DM, IDM>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
    undo: &RuntimeListMoveUndo,
) -> bool {
    match (recipe, undo) {
        (RuntimeListRecipe::Ruin { sources, .. }, RuntimeListMoveUndo::Ruin(placements)) => {
            ruin_left_solution_unchanged(sources, placements)
        }
        (RuntimeListRecipe::GroupRuin { plan, .. }, RuntimeListMoveUndo::Ruin(placements)) => {
            group_ruin_left_solution_unchanged(plan, placements)
        }
        _ => false,
    }
}

/// Whether the application of `recipe` that returned `undo` only reversed
/// whole lists, read after the move.
pub(super) fn recipe_left_lists_reversed<S, V, DM, IDM, D>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
    undo: &RuntimeListMoveUndo,
    score_director: &D,
) -> bool
where
    S: PlanningSolution,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    D: Director<S>,
{
    match (recipe, undo) {
        (
            RuntimeListRecipe::Reverse {
                access,
                coordinates,
            },
            RuntimeListMoveUndo::None,
        ) => match access.view() {
            MoveAccessRef::Static(access) => {
                reverse_left_list_reversed(access, *coordinates, score_director)
            }
            MoveAccessRef::Generated(access) => {
                reverse_left_list_reversed(access, *coordinates, score_director)
            }
            MoveAccessRef::Dynamic(access) => {
                reverse_left_list_reversed(access.slot, *coordinates, score_director)
            }
        },
        (
            RuntimeListRecipe::Ruin {
                access, sources, ..
            },
            RuntimeListMoveUndo::Ruin(placements),
        ) => match access.view() {
            MoveAccessRef::Static(access) => {
                ruin_left_lists_reversed(access, sources, placements, score_director)
            }
            MoveAccessRef::Generated(access) => {
                ruin_left_lists_reversed(access, sources, placements, score_director)
            }
            MoveAccessRef::Dynamic(access) => {
                ruin_left_lists_reversed(&access, sources, placements, score_director)
            }
        },
        (RuntimeListRecipe::Repartition { plan, .. }, RuntimeListMoveUndo::None) => plan.reversed(),
        (RuntimeListRecipe::GroupRuin { access, plan }, RuntimeListMoveUndo::Ruin(placements)) => {
            match access.view() {
                MoveAccessRef::Static(access) => {
                    group_ruin_left_lists_reversed(access, plan, placements, score_director)
                }
                MoveAccessRef::Generated(access) => {
                    group_ruin_left_lists_reversed(access, plan, placements, score_director)
                }
                MoveAccessRef::Dynamic(access) => {
                    group_ruin_left_lists_reversed(&access, plan, placements, score_director)
                }
            }
        }
        _ => false,
    }
}
