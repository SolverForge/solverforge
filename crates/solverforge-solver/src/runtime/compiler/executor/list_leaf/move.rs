use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::heuristic::r#move::list_kernel::{
    change_do_move, change_is_doable, change_undo_move, group_change_do_move,
    group_change_is_doable, group_change_undo_move, group_ruin_do_move, group_ruin_is_doable,
    group_ruin_undo_move, group_swap_do_move, group_swap_is_doable, group_swap_undo_move,
    k_opt_do_move, k_opt_is_doable, k_opt_undo_move, multi_swap_do_move, multi_swap_is_doable,
    multi_swap_undo_move, permute_do_move, permute_is_doable, repartition_apply,
    repartition_is_doable, reverse_do_move, reverse_is_doable, ruin_do_move, ruin_is_doable,
    ruin_undo_move, sublist_change_do_move, sublist_change_is_doable, sublist_change_undo_move,
    sublist_swap_do_move, sublist_swap_is_doable, sublist_swap_undo_move, swap_do_move,
    swap_is_doable,
};
use crate::heuristic::r#move::{Move, MoveTabuSignature};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::stats::CandidateTraceIdentity;

use super::move_access::{DynamicRuinAccess, RuntimeListMoveAccess};
use super::recipe::{recipe_access, recipe_entity_indices, recipe_family, RuntimeListMoveUndo};
use super::recipe_identity::{recipe_candidate_trace_identity, recipe_tabu_signature};
use super::recipe_outcome::{recipe_left_lists_reversed, recipe_left_solution_unchanged};
use super::spec::RuntimeListRecipe;

// Select the access type once so a mutation transfers native values by ownership.
macro_rules! element_move {
    ($access:expr, $kernel:ident, $($arg:expr),+ $(,)?) => {
        match $access {
            RuntimeListMoveAccess::Static(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Generated(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Dynamic { slot, .. } => $kernel(slot, $($arg),+),
        }
    };
}

macro_rules! ruin_move {
    ($access:expr, $kernel:ident, $($arg:expr),+ $(,)?) => {
        match $access {
            RuntimeListMoveAccess::Static(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Generated(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Dynamic {
                slot, ownership_policy, precedence_policy, ..
            } => $kernel(&DynamicRuinAccess {
                slot, ownership: *ownership_policy, precedence: *precedence_policy,
            }, $($arg),+),
        }
    };
}

mod replay;

#[cfg_attr(test, derive(Clone))]
pub(crate) struct RuntimeListMove<'a, S, V, DM, IDM> {
    recipe: RuntimeListRecipe<'a, S, V>,
    entity_indices: SmallVec<[usize; 8]>,
    _phantom: PhantomData<fn() -> (DM, IDM)>,
}

impl<'a, S, V, DM, IDM> RuntimeListMove<'a, S, V, DM, IDM> {
    pub(super) fn new(recipe: RuntimeListRecipe<'a, S, V>) -> Self {
        let entity_indices = recipe_entity_indices(&recipe);
        Self {
            recipe,
            entity_indices,
            _phantom: PhantomData,
        }
    }

    #[cfg(test)]
    pub(super) fn into_recipe(self) -> RuntimeListRecipe<'a, S, V> {
        self.recipe
    }

    pub(super) fn recipe(&self) -> &RuntimeListRecipe<'a, S, V> {
        &self.recipe
    }

    pub(super) fn owners(&self) -> &[usize] {
        match &self.recipe {
            RuntimeListRecipe::Repartition { plan, .. } => &plan.owners,
            _ => &self.entity_indices,
        }
    }

    fn access(&self) -> &RuntimeListMoveAccess<S, V> {
        recipe_access(&self.recipe)
    }
}

impl<S, V, DM, IDM> fmt::Debug for RuntimeListMove<'_, S, V, DM, IDM> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeListMove")
            .field("family", &recipe_family(&self.recipe))
            .field("access", self.access())
            .field("entity_indices", &self.owners())
            .finish()
    }
}

impl<S, V, DM, IDM> Move<S> for RuntimeListMove<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Undo = RuntimeListMoveUndo;

    fn is_doable<D: Director<S>>(&self, score_director: &D) -> bool {
        match &self.recipe {
            RuntimeListRecipe::Change {
                access,
                coordinates,
            } => element_move!(*access, change_is_doable, *coordinates, score_director),
            RuntimeListRecipe::Swap {
                access,
                coordinates,
            } => element_move!(*access, swap_is_doable, *coordinates, score_director),
            RuntimeListRecipe::Permute {
                access,
                coordinates,
                permutation,
                ..
            } => element_move!(
                *access,
                permute_is_doable,
                *coordinates,
                permutation,
                score_director
            ),
            RuntimeListRecipe::Reverse {
                access,
                coordinates,
            } => element_move!(*access, reverse_is_doable, *coordinates, score_director),
            RuntimeListRecipe::SublistChange {
                access,
                coordinates,
            } => element_move!(
                *access,
                sublist_change_is_doable,
                *coordinates,
                score_director
            ),
            RuntimeListRecipe::SublistSwap {
                access,
                coordinates,
            } => element_move!(
                *access,
                sublist_swap_is_doable,
                *coordinates,
                score_director
            ),
            RuntimeListRecipe::KOpt {
                access,
                entity,
                cuts,
                reconnection,
                ..
            } => element_move!(
                *access,
                k_opt_is_doable,
                cuts,
                reconnection,
                *entity,
                score_director
            ),
            RuntimeListRecipe::Ruin {
                access, sources, ..
            } => ruin_move!(*access, ruin_is_doable, sources, score_director),
            RuntimeListRecipe::MultiSwap {
                access,
                coordinates,
                ..
            } => element_move!(*access, multi_swap_is_doable, coordinates, score_director),
            RuntimeListRecipe::GroupChange {
                access,
                coordinates,
            } => element_move!(*access, group_change_is_doable, coordinates, score_director),
            RuntimeListRecipe::GroupSwap {
                access,
                coordinates,
            } => element_move!(*access, group_swap_is_doable, coordinates, score_director),
            RuntimeListRecipe::Repartition { access, plan } => {
                ruin_move!(*access, repartition_is_doable, plan, score_director)
            }
            RuntimeListRecipe::GroupRuin { access, plan } => {
                ruin_move!(
                    *access,
                    group_ruin_is_doable,
                    plan,
                    self.owners(),
                    score_director
                )
            }
        }
    }

    fn do_move<D: Director<S>>(&self, score_director: &mut D) -> Self::Undo {
        match &self.recipe {
            RuntimeListRecipe::Change {
                access,
                coordinates,
            } => {
                element_move!(*access, change_do_move, *coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::Swap {
                access,
                coordinates,
            } => {
                element_move!(*access, swap_do_move, *coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::Permute {
                access,
                coordinates,
                permutation,
                ..
            } => {
                element_move!(
                    *access,
                    permute_do_move,
                    *coordinates,
                    permutation,
                    score_director
                );
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::Reverse {
                access,
                coordinates,
            } => {
                element_move!(*access, reverse_do_move, *coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::SublistChange {
                access,
                coordinates,
            } => {
                element_move!(
                    *access,
                    sublist_change_do_move,
                    *coordinates,
                    score_director
                );
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::SublistSwap {
                access,
                coordinates,
            } => {
                element_move!(*access, sublist_swap_do_move, *coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::KOpt {
                access,
                entity,
                cuts,
                reconnection,
                ..
            } => RuntimeListMoveUndo::KOpt(element_move!(
                *access,
                k_opt_do_move,
                cuts,
                reconnection,
                *entity,
                score_director,
            )),
            RuntimeListRecipe::Ruin {
                access,
                sources,
                skip_empty_destinations,
                destinations,
            } => RuntimeListMoveUndo::Ruin(ruin_move!(
                *access,
                ruin_do_move,
                sources,
                *skip_empty_destinations,
                destinations,
                score_director,
            )),
            RuntimeListRecipe::MultiSwap {
                access,
                coordinates,
                ..
            } => {
                element_move!(
                    *access,
                    multi_swap_do_move,
                    coordinates,
                    &self.entity_indices,
                    score_director
                );
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::GroupChange {
                access,
                coordinates,
            } => {
                element_move!(*access, group_change_do_move, coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::GroupSwap {
                access,
                coordinates,
            } => {
                element_move!(*access, group_swap_do_move, coordinates, score_director);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::Repartition { access, plan } => {
                ruin_move!(*access, repartition_apply, plan, score_director, false);
                RuntimeListMoveUndo::None
            }
            RuntimeListRecipe::GroupRuin { access, plan } => RuntimeListMoveUndo::Ruin(ruin_move!(
                *access,
                group_ruin_do_move,
                plan,
                self.owners(),
                score_director
            )),
        }
    }

    fn undo_move<D: Director<S>>(&self, score_director: &mut D, undo: Self::Undo) {
        match (&self.recipe, undo) {
            (
                RuntimeListRecipe::Change {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(*access, change_undo_move, *coordinates, score_director),
            (
                RuntimeListRecipe::Swap {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(*access, swap_do_move, *coordinates, score_director),
            (
                RuntimeListRecipe::Permute {
                    access,
                    coordinates,
                    inverse_permutation,
                    ..
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(
                *access,
                permute_do_move,
                *coordinates,
                inverse_permutation.as_slice(),
                score_director,
            ),
            (
                RuntimeListRecipe::Reverse {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(*access, reverse_do_move, *coordinates, score_director),
            (
                RuntimeListRecipe::SublistChange {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(
                *access,
                sublist_change_undo_move,
                *coordinates,
                score_director
            ),
            (
                RuntimeListRecipe::SublistSwap {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(
                *access,
                sublist_swap_undo_move,
                *coordinates,
                score_director
            ),
            (RuntimeListRecipe::KOpt { access, entity, .. }, RuntimeListMoveUndo::KOpt(values)) => {
                element_move!(*access, k_opt_undo_move, *entity, values, score_director)
            }
            (_, RuntimeListMoveUndo::Ruin(steps)) => self.undo_repair(score_director, &steps),
            (
                RuntimeListRecipe::MultiSwap {
                    access,
                    coordinates,
                    ..
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(
                *access,
                multi_swap_undo_move,
                coordinates,
                &self.entity_indices,
                score_director
            ),
            (
                RuntimeListRecipe::GroupChange {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(*access, group_change_undo_move, coordinates, score_director),
            (
                RuntimeListRecipe::GroupSwap {
                    access,
                    coordinates,
                },
                RuntimeListMoveUndo::None,
            ) => element_move!(*access, group_swap_undo_move, coordinates, score_director),
            (RuntimeListRecipe::Repartition { access, plan }, RuntimeListMoveUndo::None) => {
                ruin_move!(*access, repartition_apply, plan, score_director, true)
            }
            _ => panic!("runtime list move undo shape must match recipe"),
        }
    }

    fn descriptor_index(&self) -> usize {
        self.access().descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        self.owners()
    }

    fn variable_name(&self) -> &str {
        self.access().variable_name()
    }

    fn telemetry_label(&self) -> &'static str {
        match &self.recipe {
            RuntimeListRecipe::Change { .. } => "runtime_list_change",
            RuntimeListRecipe::Swap { .. } => "runtime_list_swap",
            RuntimeListRecipe::Permute { .. } => "runtime_list_permute",
            RuntimeListRecipe::Reverse { .. } => "runtime_list_reverse",
            RuntimeListRecipe::SublistChange { .. } => "runtime_sublist_change",
            RuntimeListRecipe::SublistSwap { .. } => "runtime_sublist_swap",
            RuntimeListRecipe::KOpt { .. } => "runtime_k_opt",
            RuntimeListRecipe::Ruin { .. } => "runtime_list_ruin",
            RuntimeListRecipe::MultiSwap { .. } => "runtime_list_multi_swap",
            RuntimeListRecipe::GroupChange { .. } => "runtime_list_group_change",
            RuntimeListRecipe::GroupSwap { .. } => "runtime_list_group_swap",
            RuntimeListRecipe::Repartition { .. } => "runtime_list_repartition",
            RuntimeListRecipe::GroupRuin { plan, .. } if plan.regional => {
                "runtime_list_regional_repair"
            }
            RuntimeListRecipe::GroupRuin { plan, .. } if plan.chain => "runtime_list_chain",
            RuntimeListRecipe::GroupRuin { plan, .. } if plan.eliminate => "runtime_list_eliminate",
            RuntimeListRecipe::GroupRuin { .. } => "runtime_list_group_ruin",
        }
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        recipe_left_solution_unchanged(&self.recipe, undo)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, score_director: &D) -> bool {
        recipe_left_lists_reversed(&self.recipe, undo, score_director)
    }

    fn requires_score_improvement(&self) -> bool {
        matches!(
            self.recipe,
            RuntimeListRecipe::MultiSwap {
                require_score_improvement: true,
                ..
            }
        )
    }

    fn tabu_signature<D: Director<S>>(&self, score_director: &D) -> Cow<'_, MoveTabuSignature> {
        Cow::Owned(recipe_tabu_signature(
            &self.recipe,
            self.owners(),
            score_director,
        ))
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        recipe_candidate_trace_identity(&self.recipe)
    }
}
