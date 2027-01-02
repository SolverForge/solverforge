//! Tabu signatures and candidate-trace identities of runtime list moves.

use std::fmt;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;
use solverforge_scoring::Director;

use crate::heuristic::r#move::list_kernel::{
    change_candidate_trace_identity, change_tabu_signature, group_change_candidate_trace_identity,
    group_change_tabu_signature, group_ruin_candidate_trace_identity, group_ruin_tabu_signature,
    group_swap_candidate_trace_identity, group_swap_tabu_signature, k_opt_tabu_signature,
    multi_swap_tabu_signature, permute_candidate_trace_identity, permute_tabu_signature,
    repartition_candidate_trace_identity, repartition_tabu_signature,
    reverse_candidate_trace_identity, reverse_tabu_signature, ruin_tabu_signature,
    sublist_change_candidate_trace_identity, sublist_change_tabu_signature,
    sublist_swap_candidate_trace_identity, sublist_swap_tabu_signature,
    swap_candidate_trace_identity, swap_tabu_signature,
};
use crate::heuristic::r#move::MoveTabuSignature;
use crate::stats::CandidateTraceIdentity;

use super::spec::RuntimeListRecipe;

#[cfg(test)]
mod tests;

pub(super) fn recipe_tabu_signature<S, V, DM, IDM, D: Director<S>>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
    entity_indices: &[usize],
    score_director: &D,
) -> MoveTabuSignature
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    match recipe {
        RuntimeListRecipe::Repartition { access, plan } => {
            repartition_tabu_signature(access, plan, score_director)
        }
        RuntimeListRecipe::Change {
            access,
            coordinates,
        } => change_tabu_signature(access, *coordinates, score_director),
        RuntimeListRecipe::Swap {
            access,
            coordinates,
        } => swap_tabu_signature(access, *coordinates, score_director),
        RuntimeListRecipe::Permute {
            access,
            coordinates,
            permutation,
            inverse_permutation,
        } => permute_tabu_signature(
            access,
            *coordinates,
            permutation,
            inverse_permutation,
            score_director,
        ),
        RuntimeListRecipe::Reverse {
            access,
            coordinates,
        } => reverse_tabu_signature(access, *coordinates, score_director),
        RuntimeListRecipe::SublistChange {
            access,
            coordinates,
        } => sublist_change_tabu_signature(access, *coordinates, score_director),
        RuntimeListRecipe::SublistSwap {
            access,
            coordinates,
        } => sublist_swap_tabu_signature(access, *coordinates, score_director),
        RuntimeListRecipe::KOpt {
            access,
            entity,
            cuts,
            reconnection,
            variable_id,
        } => k_opt_tabu_signature(
            access,
            cuts,
            reconnection,
            *variable_id,
            *entity,
            score_director,
        ),
        RuntimeListRecipe::Ruin {
            access, sources, ..
        } => ruin_tabu_signature(access, sources, entity_indices, score_director),
        RuntimeListRecipe::MultiSwap {
            access,
            coordinates,
            ..
        } => multi_swap_tabu_signature(access, coordinates, entity_indices, score_director),
        RuntimeListRecipe::GroupChange {
            access,
            coordinates,
        } => {
            group_change_tabu_signature(access, coordinates.view(), entity_indices, score_director)
        }
        RuntimeListRecipe::GroupSwap {
            access,
            coordinates,
        } => group_swap_tabu_signature(access, coordinates.view(), entity_indices, score_director),
        RuntimeListRecipe::GroupRuin { access, plan } => {
            group_ruin_tabu_signature(access, plan, entity_indices, score_director)
        }
    }
}

pub(super) fn recipe_candidate_trace_identity<S, V, DM, IDM>(
    recipe: &RuntimeListRecipe<'_, S, V, DM, IDM>,
) -> Option<CandidateTraceIdentity>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    let identity = match recipe {
        RuntimeListRecipe::Repartition { access, plan } => {
            repartition_candidate_trace_identity(access, plan)
        }
        RuntimeListRecipe::Change {
            access,
            coordinates,
        } => change_candidate_trace_identity(access, *coordinates),
        RuntimeListRecipe::Swap {
            access,
            coordinates,
        } => swap_candidate_trace_identity(access, *coordinates),
        RuntimeListRecipe::Permute {
            access,
            coordinates,
            permutation,
            ..
        } => permute_candidate_trace_identity(access, *coordinates, permutation),
        RuntimeListRecipe::Reverse {
            access,
            coordinates,
        } => reverse_candidate_trace_identity(access, *coordinates),
        RuntimeListRecipe::SublistChange {
            access,
            coordinates,
        } => sublist_change_candidate_trace_identity(access, *coordinates),
        RuntimeListRecipe::SublistSwap {
            access,
            coordinates,
        } => sublist_swap_candidate_trace_identity(access, *coordinates),
        RuntimeListRecipe::KOpt {
            access,
            entity,
            cuts,
            reconnection,
            ..
        } => CandidateTraceIdentity::logical_move(
            access.descriptor_index(),
            access.variable_name(),
            "k_opt",
            cuts.iter().flat_map(|cut| [*entity, cut.position()]).chain(
                reconnection
                    .segment_order()
                    .iter()
                    .copied()
                    .map(usize::from),
            ),
        ),
        RuntimeListRecipe::Ruin {
            access, sources, ..
        } => CandidateTraceIdentity::logical_move(
            access.descriptor_index(),
            access.variable_name(),
            "list_ruin",
            sources.iter().flat_map(|(entity, indices)| {
                std::iter::once(entity)
                    .chain(std::iter::once(indices.len()))
                    .chain(indices.iter().copied())
            }),
        ),
        RuntimeListRecipe::MultiSwap {
            access,
            coordinates,
            ..
        } => CandidateTraceIdentity::logical_move(
            access.descriptor_index(),
            access.variable_name(),
            "list_multi_swap",
            coordinates
                .iter()
                .flat_map(|&(entity, first, second)| [entity, first, second]),
        ),
        RuntimeListRecipe::GroupChange {
            access,
            coordinates,
        } => group_change_candidate_trace_identity(access, coordinates.view()),
        RuntimeListRecipe::GroupSwap {
            access,
            coordinates,
        } => group_swap_candidate_trace_identity(access, coordinates.view()),
        RuntimeListRecipe::GroupRuin { access, plan } => {
            group_ruin_candidate_trace_identity(access, plan)
        }
    };
    Some(identity)
}
