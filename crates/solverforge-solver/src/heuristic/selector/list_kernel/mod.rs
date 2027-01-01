//! Canonical streamed full-list neighborhood kernels.
//!
//! Public selector facades retain their move and cursor types.  This module
//! owns the shared coordinate stream, frozen owner snapshot, and emission
//! boundary; it deliberately knows nothing about compiler lowering.

mod change;
mod contiguous_ruin;
#[cfg(test)]
mod dynamic_change_emission;
mod emission;
mod group;
mod k_opt;
#[cfg(test)]
mod native_ruin_emission;
mod nearby_change;
mod nearby_probe;
mod nearby_swap;
mod ownership;
mod permute;
mod precedence;
mod reverse;
mod ruin;
mod ruin_emission;
mod sublist_change;
mod sublist_swap;
mod swap;
mod window_emission;

pub(crate) use change::{ChangeCursor, DYNAMIC_CHANGE_SALTS, STATIC_CHANGE_SALTS};
pub(crate) use contiguous_ruin::{ContiguousRuinCursor, RuinDistanceProbe};
#[cfg(test)]
pub(crate) use dynamic_change_emission::DynamicChangeEmitter;
pub(crate) use emission::{ChangeEmitter, SwapEmitter};
#[cfg(test)]
pub(crate) use emission::{NativeChangeEmitter, NativeSwapEmitter};
pub(crate) use group::{
    GroupChangeCursor, GroupChangeEmitter, GroupPools, GroupSnapshot, GroupStores, GroupSwapCursor,
    GroupSwapEmitter, GroupWriters,
};
#[cfg(test)]
pub(crate) use k_opt::NativeKOptEmitter;
pub(crate) use k_opt::{KOptCursor, KOptDistanceProbe, KOptEmitter, NearbyKOptCursor};
#[cfg(test)]
pub(crate) use native_ruin_emission::NativeRuinEmitter;
pub(crate) use nearby_change::{
    NearbyChangeCursor, STATIC_NEARBY_CHANGE_ENTITY_SALT, STATIC_NEARBY_CHANGE_SOURCE_SALT,
};
#[cfg(test)]
pub(crate) use nearby_probe::NativeNearbyProbe;
pub(crate) use nearby_probe::{NearbyChangeProbe, NearbySwapProbe};
pub(crate) use nearby_swap::{
    NearbySwapCursor, STATIC_NEARBY_SWAP_ENTITY_SALT, STATIC_NEARBY_SWAP_SOURCE_SALT,
};
pub(crate) use ownership::SelectedListOwners;
pub(crate) use permute::PermuteCursor;
#[cfg(test)]
pub(crate) use permute::{count_list_permute_moves_for_len, factorial};
#[cfg(test)]
pub(crate) use precedence::FREEZE_PRIORITY;
#[cfg(test)]
pub(crate) use precedence::{
    critical_analysis, filtered_move_count, filtered_multi_support_swap_count,
    multi_critical_ruin_count, CriticalAnalysis, NativePrecedenceEmitter,
};
pub(crate) use precedence::{critical_analysis_from_graph, PrecedenceCursor, PrecedenceEmitter};
pub(crate) use reverse::{ReverseCursor, STATIC_REVERSE_ENTITY_SALT};
pub(crate) use ruin::{ChainDraw, RuinCursor, RuinSourcePool};
pub(crate) use ruin_emission::{MultiRuinEmitter, RuinEmitter};
pub(crate) use sublist_change::{SublistChangeCursor, STATIC_SUBLIST_CHANGE_SALTS};
pub(crate) use sublist_swap::{SublistSwapCursor, STATIC_SUBLIST_SWAP_ENTITY_SALT};
pub(crate) use swap::{SwapCursor, STATIC_SWAP_SALTS};
#[cfg(test)]
pub(crate) use window_emission::NativeWindowEmitter;
pub(crate) use window_emission::{
    PermuteEmitter, ReverseEmitter, SublistChangeEmitter, SublistSwapEmitter,
};
