//! Legality checks against the immutable recipe and its retained owners.
use super::*;
use crate::heuristic::r#move::list_kernel::{
    change_is_doable, group_change_is_doable, group_ruin_is_doable, group_swap_is_doable,
    k_opt_is_doable, multi_swap_is_doable, permute_is_doable, repartition_is_doable,
    reverse_is_doable, ruin_is_doable, sublist_change_is_doable, sublist_swap_is_doable,
    swap_is_doable,
};

impl<S, V, DM, IDM> RuntimeListMove<'_, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(crate) fn check_legality<D: Director<S>>(
        &self,
        score_director: &D,
        control: &mut impl crate::heuristic::r#move::list_kernel::Control,
    ) -> bool {
        match &self.recipe {
            RuntimeListRecipe::Change {
                access,
                coordinates,
            } => change_is_doable(access, *coordinates, score_director),
            RuntimeListRecipe::Swap {
                access,
                coordinates,
            } => swap_is_doable(access, *coordinates, score_director),
            RuntimeListRecipe::Permute {
                access,
                coordinates,
                permutation,
                ..
            } => permute_is_doable(access, *coordinates, permutation, score_director),
            RuntimeListRecipe::Reverse {
                access,
                coordinates,
            } => reverse_is_doable(access, *coordinates, score_director),
            RuntimeListRecipe::SublistChange {
                access,
                coordinates,
            } => sublist_change_is_doable(access, *coordinates, score_director),
            RuntimeListRecipe::SublistSwap {
                access,
                coordinates,
            } => sublist_swap_is_doable(access, *coordinates, score_director),
            RuntimeListRecipe::KOpt {
                access,
                entity,
                cuts,
                reconnection,
                ..
            } => k_opt_is_doable(access, cuts, reconnection, *entity, score_director),
            RuntimeListRecipe::Ruin {
                access, sources, ..
            } => ruin_move!(*access, ruin_is_doable, sources, score_director, control),
            RuntimeListRecipe::MultiSwap {
                access,
                coordinates,
                ..
            } => multi_swap_is_doable(access, coordinates, score_director),
            RuntimeListRecipe::GroupChange {
                access,
                coordinates,
            } => group_change_is_doable(access, coordinates.view(), self.owners(), score_director),
            RuntimeListRecipe::GroupSwap {
                access,
                coordinates,
            } => group_swap_is_doable(access, coordinates.view(), self.owners(), score_director),
            RuntimeListRecipe::Repartition { access, plan } => {
                ruin_move!(*access, repartition_is_doable, plan, score_director)
            }
            RuntimeListRecipe::GroupRuin { access, plan } => ruin_move!(
                *access,
                group_ruin_is_doable,
                plan,
                self.owners(),
                score_director,
                control
            ),
        }
    }
}
