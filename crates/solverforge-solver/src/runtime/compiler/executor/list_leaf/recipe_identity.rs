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

use super::move_access::{DynamicRuinAccess, RuntimeListMoveAccess};
use super::spec::RuntimeListRecipe;

macro_rules! identity {
    ($access:expr, $kernel:ident, $($arg:expr),+ $(,)?) => {
        match $access {
            RuntimeListMoveAccess::Static(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Generated(access) => $kernel(access, $($arg),+),
            RuntimeListMoveAccess::Dynamic { slot, ownership_policy, precedence_policy, .. } =>
                $kernel(&DynamicRuinAccess { slot, ownership: *ownership_policy, precedence: *precedence_policy }, $($arg),+),
        }
    };
}

pub(super) fn recipe_tabu_signature<S, V, D: Director<S>>(
    recipe: &RuntimeListRecipe<'_, S, V>,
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
            identity!(*access, repartition_tabu_signature, plan, score_director)
        }
        RuntimeListRecipe::Change {
            access,
            coordinates,
        } => identity!(*access, change_tabu_signature, *coordinates, score_director),
        RuntimeListRecipe::Swap {
            access,
            coordinates,
        } => identity!(*access, swap_tabu_signature, *coordinates, score_director),
        RuntimeListRecipe::Permute {
            access,
            coordinates,
            permutation,
            inverse_permutation,
        } => identity!(
            *access,
            permute_tabu_signature,
            *coordinates,
            permutation,
            inverse_permutation,
            score_director,
        ),
        RuntimeListRecipe::Reverse {
            access,
            coordinates,
        } => identity!(
            *access,
            reverse_tabu_signature,
            *coordinates,
            score_director
        ),
        RuntimeListRecipe::SublistChange {
            access,
            coordinates,
        } => identity!(
            *access,
            sublist_change_tabu_signature,
            *coordinates,
            score_director
        ),
        RuntimeListRecipe::SublistSwap {
            access,
            coordinates,
        } => identity!(
            *access,
            sublist_swap_tabu_signature,
            *coordinates,
            score_director
        ),
        RuntimeListRecipe::KOpt {
            access,
            entity,
            cuts,
            reconnection,
            variable_id,
        } => identity!(
            *access,
            k_opt_tabu_signature,
            cuts,
            reconnection,
            *variable_id,
            *entity,
            score_director,
        ),
        RuntimeListRecipe::Ruin {
            access, sources, ..
        } => identity!(
            *access,
            ruin_tabu_signature,
            sources,
            entity_indices,
            score_director
        ),
        RuntimeListRecipe::MultiSwap {
            access,
            coordinates,
            ..
        } => identity!(
            *access,
            multi_swap_tabu_signature,
            coordinates,
            entity_indices,
            score_director
        ),
        RuntimeListRecipe::GroupChange {
            access,
            coordinates,
        } => identity!(
            *access,
            group_change_tabu_signature,
            coordinates,
            score_director
        ),
        RuntimeListRecipe::GroupSwap {
            access,
            coordinates,
        } => identity!(
            *access,
            group_swap_tabu_signature,
            coordinates,
            score_director
        ),
        RuntimeListRecipe::GroupRuin { access, plan } => {
            identity!(
                *access,
                group_ruin_tabu_signature,
                plan,
                entity_indices,
                score_director
            )
        }
    }
}

pub(super) fn recipe_candidate_trace_identity<S, V>(
    recipe: &RuntimeListRecipe<'_, S, V>,
) -> Option<CandidateTraceIdentity>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
{
    let identity = match recipe {
        RuntimeListRecipe::Repartition { access, plan } => {
            identity!(*access, repartition_candidate_trace_identity, plan)
        }
        RuntimeListRecipe::Change {
            access,
            coordinates,
        } => identity!(*access, change_candidate_trace_identity, *coordinates),
        RuntimeListRecipe::Swap {
            access,
            coordinates,
        } => identity!(*access, swap_candidate_trace_identity, *coordinates),
        RuntimeListRecipe::Permute {
            access,
            coordinates,
            permutation,
            ..
        } => identity!(
            *access,
            permute_candidate_trace_identity,
            *coordinates,
            permutation
        ),
        RuntimeListRecipe::Reverse {
            access,
            coordinates,
        } => identity!(*access, reverse_candidate_trace_identity, *coordinates),
        RuntimeListRecipe::SublistChange {
            access,
            coordinates,
        } => identity!(
            *access,
            sublist_change_candidate_trace_identity,
            *coordinates
        ),
        RuntimeListRecipe::SublistSwap {
            access,
            coordinates,
        } => identity!(*access, sublist_swap_candidate_trace_identity, *coordinates),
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
        } => identity!(*access, group_change_candidate_trace_identity, coordinates),
        RuntimeListRecipe::GroupSwap {
            access,
            coordinates,
        } => identity!(*access, group_swap_candidate_trace_identity, coordinates),
        RuntimeListRecipe::GroupRuin { access, plan } => {
            identity!(*access, group_ruin_candidate_trace_identity, plan)
        }
    };
    Some(identity)
}
