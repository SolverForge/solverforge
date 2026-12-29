//! What a compiled list move's application did to the working solution.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::list_kernel::{
    group_ruin_left_lists_reversed, group_ruin_left_solution_unchanged, reverse_left_list_reversed,
    ruin_left_lists_reversed, ruin_left_solution_unchanged,
};

use super::move_access::{DynamicRuinAccess, RuntimeListMoveAccess};
use super::recipe::RuntimeListMoveUndo;
use super::spec::RuntimeListRecipe;

/// Whether the application of `recipe` that returned `undo` left the
/// solution as it was.
pub(super) fn recipe_left_solution_unchanged<S, V>(
    recipe: &RuntimeListRecipe<'_, S, V>,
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
pub(super) fn recipe_left_lists_reversed<S, V, D>(
    recipe: &RuntimeListRecipe<'_, S, V>,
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
        ) => match *access {
            RuntimeListMoveAccess::Static(access) => {
                reverse_left_list_reversed(access, *coordinates, score_director)
            }
            RuntimeListMoveAccess::Generated(access) => {
                reverse_left_list_reversed(access, *coordinates, score_director)
            }
            RuntimeListMoveAccess::Dynamic { slot, .. } => {
                reverse_left_list_reversed(slot, *coordinates, score_director)
            }
        },
        (
            RuntimeListRecipe::Ruin {
                access, sources, ..
            },
            RuntimeListMoveUndo::Ruin(placements),
        ) => match *access {
            RuntimeListMoveAccess::Static(access) => {
                ruin_left_lists_reversed(access, sources, placements, score_director)
            }
            RuntimeListMoveAccess::Generated(access) => {
                ruin_left_lists_reversed(access, sources, placements, score_director)
            }
            RuntimeListMoveAccess::Dynamic {
                slot,
                ownership_policy,
                precedence_policy,
                ..
            } => ruin_left_lists_reversed(
                &DynamicRuinAccess {
                    slot,
                    ownership: *ownership_policy,
                    precedence: *precedence_policy,
                },
                sources,
                placements,
                score_director,
            ),
        },
        (RuntimeListRecipe::Repartition { plan, .. }, RuntimeListMoveUndo::None) => plan.reversed(),
        (RuntimeListRecipe::GroupRuin { access, plan }, RuntimeListMoveUndo::Ruin(placements)) => {
            match *access {
                RuntimeListMoveAccess::Static(access) => {
                    group_ruin_left_lists_reversed(access, plan, placements, score_director)
                }
                RuntimeListMoveAccess::Generated(access) => {
                    group_ruin_left_lists_reversed(access, plan, placements, score_director)
                }
                RuntimeListMoveAccess::Dynamic {
                    slot,
                    ownership_policy,
                    precedence_policy,
                    ..
                } => group_ruin_left_lists_reversed(
                    &DynamicRuinAccess {
                        slot,
                        ownership: *ownership_policy,
                        precedence: *precedence_policy,
                    },
                    plan,
                    placements,
                    score_director,
                ),
            }
        }
        _ => false,
    }
}
