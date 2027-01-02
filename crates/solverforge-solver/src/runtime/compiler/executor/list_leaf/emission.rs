use std::fmt;

use smallvec::SmallVec;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::Score;

use crate::builder::context::list_access::ListAccess;
use crate::builder::context::RuntimeListSlot;
use crate::heuristic::r#move::k_opt_reconnection::KOptReconnection;
use crate::heuristic::r#move::list_kernel::{
    merged_ruin_sources, single_ruin_source, ChangeCoordinates, MultiSwapCoordinates,
    PermuteCoordinates, RecreateDestinations, ReverseCoordinates, RuinSources,
};
use crate::heuristic::r#move::metadata::hash_str;
use crate::heuristic::r#move::{CutPoint, MAX_LIST_PERMUTE_WINDOW_SIZE};
use crate::heuristic::r#move::{SegmentRelocationCoords, SegmentSwapCoords};
use crate::heuristic::selector::list_kernel::{
    ChangeEmitter, KOptEmitter, MultiRuinEmitter, PermuteEmitter, PrecedenceEmitter,
    ReverseEmitter, RuinEmitter, SublistChangeEmitter, SublistSwapEmitter, SwapEmitter,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

use super::recreate_scope::{nearby_recreate_destinations, recreates_nearby};
use super::{RuntimeListMove, RuntimeListRecipe};

/// Recipe-only physical emitter for every shared list cursor.
///
/// It borrows the frozen slot but never performs enumeration,
/// pruning, or mutation. The cursor therefore remains the sole source of
/// candidate order.
#[derive(Clone)]
pub(super) struct RuntimeListEmitter<'a, S, V, DM, IDM> {
    slot: RuntimeListSlot<'a, S, V, DM, IDM>,
    variable_name: &'static str,
    /// `hash_str(variable_name)`, resolved once for every emitted K-opt move.
    variable_id: u64,
    skip_empty_destinations: bool,
    recreate_nearby: bool,
    /// Rank outside the nearby owners for a sustained escape opening.
    pub(super) escape_rank: Option<u16>,
}

impl<'a, S, V, DM, IDM> RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new(
        slot: RuntimeListSlot<'a, S, V, DM, IDM>,
        skip_empty_destinations: bool,
    ) -> Self {
        let variable_name = slot.variable_name();
        Self {
            slot,
            variable_name,
            variable_id: hash_str(variable_name),
            skip_empty_destinations,
            recreate_nearby: false,
            escape_rank: None,
        }
    }

    /// An emitter for list ruins of `slot`, whose recreate trials only the
    /// owners near the removed elements when the slot allows it.
    pub(super) fn for_ruin(
        slot: RuntimeListSlot<'a, S, V, DM, IDM>,
        skip_empty_destinations: bool,
    ) -> Self
    where
        S: PlanningSolution,
    {
        Self {
            recreate_nearby: recreates_nearby(&slot),
            ..Self::new(slot, skip_empty_destinations)
        }
    }

    fn recreate_scope(&self) -> Option<&RuntimeListSlot<'a, S, V, DM, IDM>> {
        self.recreate_nearby.then_some(&self.slot)
    }

    fn recreate_destinations(&self, solution: &S, sources: &RuinSources) -> RecreateDestinations
    where
        S: PlanningSolution,
    {
        let Some(slot) = self.recreate_scope() else {
            return RecreateDestinations::ALL;
        };
        let nearby = nearby_recreate_destinations(slot, solution, sources);
        let Some(mut extra) = self.escape_rank.map(usize::from) else {
            return nearby;
        };
        // Pins still participate in the distance ranking. Reuse one unusable
        // place without displacing any legal destination or a ruined source.
        let Some(owners) = nearby.owners() else {
            return nearby;
        };
        let mut vacant = None;
        let descriptor = slot.descriptor_index();
        for owner in owners {
            // Owners are sorted. Skip listed indices to resolve a rank in
            // the complement without scanning the fleet again.
            if owner <= extra {
                extra += 1;
            }
            if vacant.is_none()
                && solution.is_entity_pinned(descriptor, owner)
                && !sources.iter().any(|(source, _)| source == owner)
            {
                vacant = Some(owner);
            }
        }
        let Some(vacant) = vacant else {
            return nearby;
        };
        if extra > usize::from(u16::MAX)
            || solution.is_entity_pinned(descriptor, extra)
            || ListAccess::list_len(slot, solution, extra) == 0
        {
            return nearby;
        }
        RecreateDestinations::nearby(nearby.owners().unwrap().map(|owner| {
            if owner == vacant {
                extra
            } else {
                owner
            }
        }))
    }

    pub(super) fn move_from_recipe(
        &self,
        recipe: RuntimeListRecipe<'a, S, V, DM, IDM>,
    ) -> RuntimeListMove<'a, S, V, DM, IDM> {
        RuntimeListMove::new(recipe)
    }

    pub(super) fn move_access(
        &self,
    ) -> super::move_access::RuntimeListMoveAccess<'a, S, V, DM, IDM> {
        self.slot.move_access()
    }

    pub(super) fn skip_empty_destinations(&self) -> bool {
        self.skip_empty_destinations
    }
}

impl<'a, S, V, DM, IDM> fmt::Debug for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    for<'slot> RuntimeListSlot<'slot, S, V, DM, IDM>: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeListEmitter")
            .field("slot", &self.slot)
            .field("variable_name", &self.variable_name)
            .field("skip_empty_destinations", &self.skip_empty_destinations)
            .finish()
    }
}

impl<'a, S, V, DM, IDM> ChangeEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_change(
        &self,
        source_entity: usize,
        source_position: usize,
        destination_entity: usize,
        destination_position: usize,
    ) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::Change {
            access: self.move_access(),
            coordinates: ChangeCoordinates {
                source_entity,
                source_position,
                destination_entity,
                destination_position,
            },
        })
    }
}

impl<'a, S, V, DM, IDM> SwapEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_swap(
        &self,
        first_entity: usize,
        first_position: usize,
        second_entity: usize,
        second_position: usize,
    ) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::Swap {
            access: self.move_access(),
            coordinates: crate::heuristic::r#move::list_kernel::SwapCoordinates {
                first_entity,
                first_position,
                second_entity,
                second_position,
            },
        })
    }
}

impl<'a, S, V, DM, IDM> ReverseEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_reverse(&self, entity: usize, start: usize, end: usize) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::Reverse {
            access: self.move_access(),
            coordinates: ReverseCoordinates { entity, start, end },
        })
    }
}

impl<'a, S, V, DM, IDM> PermuteEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_permute(
        &self,
        entity: usize,
        start: usize,
        end: usize,
        permutation: SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]>,
    ) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::Permute {
            access: self.move_access(),
            coordinates: PermuteCoordinates { entity, start, end },
            inverse_permutation: inverse_permutation(&permutation),
            permutation,
        })
    }
}

impl<'a, S, V, DM, IDM> SublistChangeEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_sublist_change(
        &self,
        source_entity: usize,
        source_start: usize,
        source_end: usize,
        destination_entity: usize,
        destination_position: usize,
    ) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::SublistChange {
            access: self.move_access(),
            coordinates: SegmentRelocationCoords::new(
                source_entity,
                source_start,
                source_end,
                destination_entity,
                destination_position,
            ),
        })
    }
}

impl<'a, S, V, DM, IDM> SublistSwapEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_sublist_swap(
        &self,
        first_entity: usize,
        first_start: usize,
        first_end: usize,
        second_entity: usize,
        second_start: usize,
        second_end: usize,
    ) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::SublistSwap {
            access: self.move_access(),
            coordinates: SegmentSwapCoords::new(
                first_entity,
                first_start,
                first_end,
                second_entity,
                second_start,
                second_end,
            ),
        })
    }
}

impl<'a, S, V, DM, IDM> KOptEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_k_opt(&self, cuts: &[CutPoint], reconnection: &KOptReconnection) -> Self::Move {
        let entity = cuts
            .first()
            .map(CutPoint::entity_index)
            .expect("shared K-opt cursor emits at least one cut");
        self.move_from_recipe(RuntimeListRecipe::KOpt {
            access: self.move_access(),
            entity,
            cuts: cuts.iter().copied().collect(),
            reconnection: *reconnection,
            variable_id: self.variable_id,
        })
    }
}

mod ruin;

impl<'a, S, V, DM, IDM> PrecedenceEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn emit_change(&self, entity: usize, source: usize, destination: usize) -> Self::Move {
        <Self as ChangeEmitter<S>>::emit_change(self, entity, source, entity, destination)
    }

    fn emit_swap(&self, entity: usize, first: usize, second: usize) -> Self::Move {
        <Self as SwapEmitter<S>>::emit_swap(self, entity, first, entity, second)
    }

    fn emit_reverse(&self, entity: usize, start: usize, end: usize) -> Self::Move {
        <Self as ReverseEmitter<S>>::emit_reverse(self, entity, start, end)
    }

    fn emit_sublist_swap(
        &self,
        entity: usize,
        first_start: usize,
        first_end: usize,
        second_start: usize,
        second_end: usize,
    ) -> Self::Move {
        <Self as SublistSwapEmitter<S>>::emit_sublist_swap(
            self,
            entity,
            first_start,
            first_end,
            entity,
            second_start,
            second_end,
        )
    }

    fn emit_ruin(&self, sources: RuinSources) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::Ruin {
            access: self.move_access(),
            sources: merged_ruin_sources(sources),
            skip_empty_destinations: false,
            destinations: RecreateDestinations::ALL,
        })
    }

    fn emit_sublist_change(
        &self,
        entity: usize,
        source_start: usize,
        source_end: usize,
        destination: usize,
    ) -> Self::Move {
        <Self as SublistChangeEmitter<S>>::emit_sublist_change(
            self,
            entity,
            source_start,
            source_end,
            entity,
            destination,
        )
    }

    fn emit_permute(
        &self,
        entity: usize,
        start: usize,
        end: usize,
        permutation: SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]>,
    ) -> Self::Move {
        <Self as PermuteEmitter<S>>::emit_permute(self, entity, start, end, permutation)
    }

    fn emit_multi_swap(&self, swaps: MultiSwapCoordinates) -> Self::Move {
        self.move_from_recipe(RuntimeListRecipe::MultiSwap {
            access: self.move_access(),
            coordinates: swaps,
            require_score_improvement: true,
        })
    }
}

fn inverse_permutation(permutation: &[usize]) -> SmallVec<[usize; MAX_LIST_PERMUTE_WINDOW_SIZE]> {
    let mut inverse = SmallVec::from_elem(0, permutation.len());
    for (position, &source) in permutation.iter().enumerate() {
        inverse[source] = position;
    }
    inverse
}
