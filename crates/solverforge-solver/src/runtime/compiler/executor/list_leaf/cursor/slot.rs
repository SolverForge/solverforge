use crate::list_groups::member_gap;
use rand::rngs::SmallRng;
use rand::SeedableRng;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use crate::builder::context::{list_access::ListAccess, RuntimeListSlot};
use crate::heuristic::r#move::k_opt_reconnection::KOptReconnection;
use crate::heuristic::selector::list_kernel::{
    ChangeCursor, ContiguousRuinCursor, GroupChangeCursor, GroupSwapCursor, GroupWriters,
    KOptCursor, NearbyChangeCursor, NearbyKOptCursor, NearbySwapCursor, PermuteCursor,
    PrecedenceCursor, ReverseCursor, RuinCursor, SublistChangeCursor, SublistSwapCursor,
    SwapCursor, DYNAMIC_CHANGE_SALTS, STATIC_CHANGE_SALTS, STATIC_NEARBY_CHANGE_ENTITY_SALT,
    STATIC_NEARBY_CHANGE_SOURCE_SALT, STATIC_NEARBY_SWAP_ENTITY_SALT,
    STATIC_NEARBY_SWAP_SOURCE_SALT, STATIC_REVERSE_ENTITY_SALT, STATIC_SUBLIST_CHANGE_SALTS,
    STATIC_SUBLIST_SWAP_ENTITY_SALT, STATIC_SWAP_SALTS,
};
#[cfg(test)]
use crate::heuristic::selector::move_selector::{CandidateId, CandidateStore, MoveCandidateRef};
use crate::heuristic::selector::move_selector::{MoveCursor, MoveStreamContext};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

use super::super::emission::RuntimeListEmitter;
use super::super::group_emission::GroupedRuinEmitter;
use super::super::spec::{RuinSourceShape, RuntimeListNeighborhoodSpec};
use super::super::RuntimeListMove;
use super::groups::{
    chain_sources, elimination_source, runtime_group_snapshots, runtime_grouped_ruin_emitter,
};
use super::probe::{
    runtime_ruin_source_pool, runtime_selected_owners, RuntimeKOptProbe, RuntimeNearbyProbe,
    RuntimeRuinProbe,
};

mod open;
pub(super) use open::open_slot_cursor;

pub(super) enum RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    Change(ChangeCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    NearbyChange(
        NearbyChangeCursor<
            S,
            RuntimeListEmitter<'a, S, V, DM, IDM>,
            RuntimeNearbyProbe<'a, S, V, DM, IDM>,
        >,
    ),
    Swap(SwapCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    Permute(PermuteCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    Precedence(PrecedenceCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    NearbySwap(
        NearbySwapCursor<
            S,
            RuntimeListEmitter<'a, S, V, DM, IDM>,
            RuntimeNearbyProbe<'a, S, V, DM, IDM>,
        >,
    ),
    SublistChange(SublistChangeCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    SublistSwap(SublistSwapCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    Reverse(ReverseCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    KOpt(KOptCursor<'a, S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    NearbyKOpt(
        NearbyKOptCursor<
            'a,
            S,
            RuntimeListEmitter<'a, S, V, DM, IDM>,
            RuntimeKOptProbe<'a, S, V, DM, IDM>,
        >,
    ),
    Ruin(RuinCursor<S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    GroupRuin(RuinCursor<S, GroupedRuinEmitter<'a, S, V, DM, IDM>>),
    ContiguousRuin(
        ContiguousRuinCursor<
            S,
            RuntimeListEmitter<'a, S, V, DM, IDM>,
            RuntimeRuinProbe<'a, S, V, DM, IDM>,
        >,
    ),
    ContiguousGroupRuin(
        ContiguousRuinCursor<
            S,
            GroupedRuinEmitter<'a, S, V, DM, IDM>,
            RuntimeRuinProbe<'a, S, V, DM, IDM>,
        >,
    ),
    GroupChange(GroupChangeCursor<'a, S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    GroupSwap(GroupSwapCursor<'a, S, RuntimeListEmitter<'a, S, V, DM, IDM>>),
    Empty,
}

impl<'a, S, V, DM, IDM> RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn pull<'d, W: crate::stats::choice::Observe>(
        &mut self,
        solution: &S,
        work: &mut W,
        timing: impl FnOnce(usize) -> Option<solverforge_scoring::PrecedenceTiming<'d>>,
        writers: &mut GroupWriters<'a>,
    ) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        // Keep unobserved discovery in the same concrete dispatch as sizing.
        match self {
            Self::Precedence(cursor) => cursor.pull_with_timing(work, timing),
            Self::GroupChange(cursor) => cursor.pull(work, writers),
            Self::GroupSwap(cursor) => cursor.pull(work, writers),
            Self::Ruin(cursor) if W::CAN_STOP || work.meter().is_some() => {
                cursor.pull(solution, work)
            }
            Self::Change(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbyChange(cursor) => cursor.next_owned_candidate(solution),
            Self::Swap(cursor) => cursor.next_owned_candidate(solution),
            Self::Permute(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbySwap(cursor) => cursor.next_owned_candidate(solution),
            Self::SublistChange(cursor) => cursor.next_owned_candidate(solution),
            Self::SublistSwap(cursor) => cursor.next_owned_candidate(solution),
            Self::Reverse(cursor) => cursor.next_owned_candidate(solution),
            Self::KOpt(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbyKOpt(cursor) => cursor.next_owned_candidate(solution),
            Self::Ruin(cursor) => cursor.next_owned_candidate(solution),
            Self::GroupRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::ContiguousRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::ContiguousGroupRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::Empty => None,
        }
    }
}

#[cfg(test)]
impl<'a, S, V, DM, IDM> RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    /// Only slots supporting retained discovery have a candidate store.
    pub(super) fn store_mut(
        &mut self,
    ) -> Option<&mut CandidateStore<S, RuntimeListMove<'a, S, V, DM, IDM>>> {
        match self {
            Self::Change(cursor) => Some(&mut cursor.store),
            Self::NearbyChange(cursor) => Some(&mut cursor.store),
            Self::Swap(cursor) => Some(&mut cursor.store),
            Self::Permute(cursor) => Some(&mut cursor.store),
            Self::Precedence(cursor) => Some(&mut cursor.store),
            Self::NearbySwap(cursor) => Some(&mut cursor.store),
            Self::SublistChange(cursor) => Some(&mut cursor.store),
            Self::SublistSwap(cursor) => Some(&mut cursor.store),
            Self::Reverse(cursor) => Some(&mut cursor.store),
            Self::KOpt(cursor) => Some(&mut cursor.store),
            Self::NearbyKOpt(cursor) => Some(&mut cursor.store),
            Self::Ruin(cursor) => Some(&mut cursor.store),
            Self::GroupRuin(cursor) => Some(&mut cursor.store),
            Self::ContiguousRuin(cursor) => Some(&mut cursor.store),
            Self::ContiguousGroupRuin(cursor) => Some(&mut cursor.store),
            Self::GroupChange(_) | Self::GroupSwap(_) | Self::Empty => None,
        }
    }
}

#[cfg(test)]
impl<'a, S, V, DM, IDM> MoveCursor<S, RuntimeListMove<'a, S, V, DM, IDM>>
    for RuntimeListSlotCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn next_owned_candidate(&mut self, solution: &S) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        match self {
            Self::Change(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbyChange(cursor) => cursor.next_owned_candidate(solution),
            Self::Swap(cursor) => cursor.next_owned_candidate(solution),
            Self::Permute(cursor) => cursor.next_owned_candidate(solution),
            Self::Precedence(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbySwap(cursor) => cursor.next_owned_candidate(solution),
            Self::SublistChange(cursor) => cursor.next_owned_candidate(solution),
            Self::SublistSwap(cursor) => cursor.next_owned_candidate(solution),
            Self::Reverse(cursor) => cursor.next_owned_candidate(solution),
            Self::KOpt(cursor) => cursor.next_owned_candidate(solution),
            Self::NearbyKOpt(cursor) => cursor.next_owned_candidate(solution),
            Self::Ruin(cursor) => cursor.next_owned_candidate(solution),
            Self::GroupRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::ContiguousRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::ContiguousGroupRuin(cursor) => cursor.next_owned_candidate(solution),
            Self::GroupChange(_) | Self::GroupSwap(_) => {
                unreachable!("group candidates require a pull with group writers")
            }
            Self::Empty => None,
        }
    }

    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        match self {
            Self::Change(cursor) => cursor.next_candidate(solution),
            Self::NearbyChange(cursor) => cursor.next_candidate(solution),
            Self::Swap(cursor) => cursor.next_candidate(solution),
            Self::Permute(cursor) => cursor.next_candidate(solution),
            Self::Precedence(cursor) => cursor.next_candidate(solution),
            Self::NearbySwap(cursor) => cursor.next_candidate(solution),
            Self::SublistChange(cursor) => cursor.next_candidate(solution),
            Self::SublistSwap(cursor) => cursor.next_candidate(solution),
            Self::Reverse(cursor) => cursor.next_candidate(solution),
            Self::KOpt(cursor) => cursor.next_candidate(solution),
            Self::NearbyKOpt(cursor) => cursor.next_candidate(solution),
            Self::Ruin(cursor) => cursor.next_candidate(solution),
            Self::GroupRuin(cursor) => cursor.next_candidate(solution),
            Self::ContiguousRuin(cursor) => cursor.next_candidate(solution),
            Self::ContiguousGroupRuin(cursor) => cursor.next_candidate(solution),
            Self::GroupChange(_) | Self::GroupSwap(_) => {
                unreachable!("group candidates require a pull with group writers")
            }
            Self::Empty => None,
        }
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeListMove<'a, S, V, DM, IDM>>> {
        match self {
            Self::Change(cursor) => cursor.candidate(id),
            Self::NearbyChange(cursor) => cursor.candidate(id),
            Self::Swap(cursor) => cursor.candidate(id),
            Self::Permute(cursor) => cursor.candidate(id),
            Self::Precedence(cursor) => cursor.candidate(id),
            Self::NearbySwap(cursor) => cursor.candidate(id),
            Self::SublistChange(cursor) => cursor.candidate(id),
            Self::SublistSwap(cursor) => cursor.candidate(id),
            Self::Reverse(cursor) => cursor.candidate(id),
            Self::KOpt(cursor) => cursor.candidate(id),
            Self::NearbyKOpt(cursor) => cursor.candidate(id),
            Self::Ruin(cursor) => cursor.candidate(id),
            Self::GroupRuin(cursor) => cursor.candidate(id),
            Self::ContiguousRuin(cursor) => cursor.candidate(id),
            Self::ContiguousGroupRuin(cursor) => cursor.candidate(id),
            Self::GroupChange(_) | Self::GroupSwap(_) => {
                unreachable!("group candidates require a pull with group writers")
            }
            Self::Empty => None,
        }
    }

    fn take_candidate(&mut self, id: CandidateId) -> RuntimeListMove<'a, S, V, DM, IDM> {
        match self {
            Self::Change(cursor) => cursor.take_candidate(id),
            Self::NearbyChange(cursor) => cursor.take_candidate(id),
            Self::Swap(cursor) => cursor.take_candidate(id),
            Self::Permute(cursor) => cursor.take_candidate(id),
            Self::Precedence(cursor) => cursor.take_candidate(id),
            Self::NearbySwap(cursor) => cursor.take_candidate(id),
            Self::SublistChange(cursor) => cursor.take_candidate(id),
            Self::SublistSwap(cursor) => cursor.take_candidate(id),
            Self::Reverse(cursor) => cursor.take_candidate(id),
            Self::KOpt(cursor) => cursor.take_candidate(id),
            Self::NearbyKOpt(cursor) => cursor.take_candidate(id),
            Self::Ruin(cursor) => cursor.take_candidate(id),
            Self::GroupRuin(cursor) => cursor.take_candidate(id),
            Self::ContiguousRuin(cursor) => cursor.take_candidate(id),
            Self::ContiguousGroupRuin(cursor) => cursor.take_candidate(id),
            Self::GroupChange(_) | Self::GroupSwap(_) => {
                unreachable!("group candidates require a pull with group writers")
            }
            Self::Empty => panic!("empty runtime list slot has no candidate to take"),
        }
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        match self {
            Self::Change(cursor) => cursor.release_candidate(id),
            Self::NearbyChange(cursor) => cursor.release_candidate(id),
            Self::Swap(cursor) => cursor.release_candidate(id),
            Self::Permute(cursor) => cursor.release_candidate(id),
            Self::Precedence(cursor) => cursor.release_candidate(id),
            Self::NearbySwap(cursor) => cursor.release_candidate(id),
            Self::SublistChange(cursor) => cursor.release_candidate(id),
            Self::SublistSwap(cursor) => cursor.release_candidate(id),
            Self::Reverse(cursor) => cursor.release_candidate(id),
            Self::KOpt(cursor) => cursor.release_candidate(id),
            Self::NearbyKOpt(cursor) => cursor.release_candidate(id),
            Self::Ruin(cursor) => cursor.release_candidate(id),
            Self::GroupRuin(cursor) => cursor.release_candidate(id),
            Self::ContiguousRuin(cursor) => cursor.release_candidate(id),
            Self::ContiguousGroupRuin(cursor) => cursor.release_candidate(id),
            Self::GroupChange(_) | Self::GroupSwap(_) => {
                unreachable!("group candidates require a pull with group writers")
            }
            Self::Empty => false,
        }
    }
}

pub(super) fn open_pending<'a, S, V, DM, IDM>(
    spec: RuntimeListNeighborhoodSpec,
    move_access: RuntimeListSlot<'a, S, V, DM, IDM>,
    solution: &S,
    context: MoveStreamContext,
    patterns: &'a [KOptReconnection],
    seed: Option<u64>,
    work: &mut impl crate::stats::choice::Observe,
) -> Option<RuntimeListSlotCursor<'a, S, V, DM, IDM>>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + std::fmt::Debug + 'static,
    DM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + std::fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let slot = &move_access;
    let descriptor_index = slot.descriptor_index();
    let cursor = match spec {
        RuntimeListNeighborhoodSpec::Ruin { .. } => open::open_ruin(
            spec,
            move_access,
            solution,
            |entity| S::HAS_PINNED_ENTITIES && solution.is_entity_pinned(descriptor_index, entity),
            context,
            seed.expect("ruin seed"),
            work,
        )?,
        RuntimeListNeighborhoodSpec::GroupChange {
            max_member_distance,
        } => {
            let entity_lens = super::groups::list_lengths(slot, solution, work)?;
            RuntimeListSlotCursor::GroupChange(GroupChangeCursor::new(
                RuntimeListEmitter::new(move_access, false),
                runtime_group_snapshots(slot, solution, work)?,
                entity_lens,
                context,
                max_member_distance.map(member_gap),
                descriptor_index,
            ))
        }
        RuntimeListNeighborhoodSpec::GroupSwap => {
            RuntimeListSlotCursor::GroupSwap(GroupSwapCursor::new(
                RuntimeListEmitter::new(move_access, false),
                runtime_group_snapshots(slot, solution, work)?,
                context,
                descriptor_index,
                work,
            )?)
        }
        _ => {
            let mut durations = (matches!(spec, RuntimeListNeighborhoodSpec::Precedence)
                && slot.precedence_policy().is_explicit())
            .then(Vec::new);
            let graph = super::precedence::runtime_precedence_graph(
                slot,
                solution,
                durations.as_mut(),
                work,
            )
            .ok()?;
            return Some(open_slot_cursor(
                spec,
                move_access,
                solution,
                context,
                patterns,
                graph,
                durations,
            ));
        }
    };
    (!work.stopped()).then_some(cursor)
}
