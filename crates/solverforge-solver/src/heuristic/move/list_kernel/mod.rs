//! Shared mutation primitives for list-neighborhood moves.
//!
//! Public static move structs, descriptor-resolved dynamic moves, and the
//! eventual runtime list-slot carrier delegate here. This module has no
//! selector order or compiler lowering logic.

mod access;
mod budget;
pub(crate) use budget::{Control, RepairBudget, RepairRecord};
mod change;
mod group;
mod group_opening;
pub(crate) use group_opening::{GroupId, GroupRef, GroupTable, GroupView};
mod group_ruin;
mod k_opt;
mod mirror;
mod multi_swap;
mod permute;
mod range_access;
#[cfg(test)]
mod range_static;
mod recreate_destinations;
mod repartition;
mod replay;
mod reverse;
pub(crate) use replay::replay_placements;
mod ruin;
mod ruin_access;
mod ruin_recreate;
mod ruin_sources;
mod splices;
mod sublist_change;
mod sublist_swap;
mod swap;

pub(crate) use access::{ListChangeAccess, ListMoveAccess, ListSwapAccess};
#[cfg(test)]
pub(crate) use access::{StaticListChangeAccess, StaticListSwapAccess};
pub(crate) use change::{
    change_candidate_trace_identity, change_do_move, change_is_doable, change_tabu_signature,
    change_undo_move, ChangeCoordinates,
};
pub(crate) use group::{
    group_change_candidate_trace_identity, group_change_do_move, group_change_is_doable,
    group_change_tabu_signature, group_change_undo_move, group_swap_candidate_trace_identity,
    group_swap_do_move, group_swap_is_doable, group_swap_tabu_signature, group_swap_undo_move,
    GroupChangeCoordinates, GroupChangeView, GroupSnapshot, GroupSwapCoordinates, GroupSwapView,
    MemberCoordinates, SwapTable,
};
pub(crate) use group_ruin::{
    group_ruin_candidate_trace_identity, group_ruin_do_move, group_ruin_is_doable,
    group_ruin_left_solution_unchanged, group_ruin_tabu_signature, group_ruin_trial,
    group_ruin_undo_move, GroupRuinPlan,
};
pub(crate) use k_opt::{
    k_opt_do_move, k_opt_is_doable, k_opt_tabu_signature, k_opt_undo_move, KOptUndo,
};
pub(crate) use mirror::{group_ruin_left_lists_reversed, ruin_left_lists_reversed};
#[cfg(test)]
pub(crate) use multi_swap::multi_swap_entity_indices;
pub(crate) use multi_swap::{
    multi_swap_do_move, multi_swap_is_doable, multi_swap_tabu_signature, multi_swap_undo_move,
    MultiSwapCoordinates,
};
pub(crate) use permute::{
    permute_candidate_trace_identity, permute_do_move, permute_is_doable, permute_tabu_signature,
    PermuteCoordinates,
};
pub(crate) use range_access::{ListRangeAccess, ListReverseAccess, ListWindowAccess};
#[cfg(test)]
pub(crate) use range_static::StaticListReverseAccess;
#[cfg(test)]
pub(crate) use range_static::StaticListWindowAccess;
pub(crate) use recreate_destinations::{RecreateDestinations, RECREATE_NEARBY_OWNERS};
pub(crate) use repartition::{
    repartition_apply, repartition_candidate_trace_identity, repartition_is_doable,
    repartition_tabu_signature, Repartition,
};
pub(crate) use reverse::{
    reverse_candidate_trace_identity, reverse_do_move, reverse_is_doable,
    reverse_left_list_reversed, reverse_tabu_signature, ReverseCoordinates,
};
#[cfg(test)]
pub(crate) use ruin::final_positions_after_insertions;
pub(crate) use ruin::{
    merged_ruin_sources, ruin_do_move, ruin_is_doable, ruin_left_solution_unchanged,
    ruin_tabu_signature, ruin_trial, ruin_undo_move, single_ruin_source, RuinUndo,
};
#[cfg(test)]
pub(crate) use ruin::{ruin_count, ruin_entity_indices};
#[cfg(test)]
pub(crate) use ruin_access::StaticListRuinAccess;
pub(crate) use ruin_access::{ListRuinAccess, TrialAdvance};
pub(crate) use ruin_sources::RuinSources;
pub(crate) use sublist_change::{
    sublist_change_candidate_trace_identity, sublist_change_do_move, sublist_change_is_doable,
    sublist_change_tabu_signature, sublist_change_undo_move,
};
pub(crate) use sublist_swap::{
    sublist_swap_candidate_trace_identity, sublist_swap_do_move, sublist_swap_is_doable,
    sublist_swap_tabu_signature, sublist_swap_undo_move,
};
pub(crate) use swap::{
    swap_candidate_trace_identity, swap_do_move, swap_is_doable, swap_tabu_signature,
    SwapCoordinates,
};
