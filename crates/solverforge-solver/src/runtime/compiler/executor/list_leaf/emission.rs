use std::fmt;
use std::marker::PhantomData;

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

use super::move_access::RuntimeListMoveAccess;
use super::recreate_scope::{nearby_recreate_destinations, recreates_nearby};
use super::{RuntimeListMove, RuntimeListRecipe};

/// Recipe-only physical emitter for every shared list cursor.
///
/// It owns the meter-free move access but never performs enumeration,
/// pruning, or mutation. The cursor therefore remains the sole source of
/// candidate order.
#[derive(Clone)]
pub(super) struct RuntimeListEmitter<'a, S, V, DM, IDM> {
    move_access: &'a RuntimeListMoveAccess<S, V>,
    variable_name: &'static str,
    /// `hash_str(variable_name)`, resolved once for every emitted K-opt move.
    variable_id: u64,
    skip_empty_destinations: bool,
    /// The slot whose distance meter ranks the owners a ruin's recreate
    /// trials; `None` lets every ruin trial every owner.
    recreate_scope: Option<&'a RuntimeListSlot<S, V, DM, IDM>>,
    _phantom: PhantomData<fn() -> (S, DM, IDM)>,
}

impl<'a, S, V, DM, IDM> RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    pub(super) fn new(
        slot: &RuntimeListSlot<S, V, DM, IDM>,
        move_access: &'a RuntimeListMoveAccess<S, V>,
        skip_empty_destinations: bool,
    ) -> Self {
        let variable_name = slot.variable_name();
        Self {
            move_access,
            variable_name,
            variable_id: hash_str(variable_name),
            skip_empty_destinations,
            recreate_scope: None,
            _phantom: PhantomData,
        }
    }

    /// An emitter for list ruins of `slot`, whose recreate trials only the
    /// owners near the removed elements when the slot allows it.
    pub(super) fn for_ruin(
        slot: &'a RuntimeListSlot<S, V, DM, IDM>,
        move_access: &'a RuntimeListMoveAccess<S, V>,
        skip_empty_destinations: bool,
    ) -> Self
    where
        S: PlanningSolution,
    {
        Self {
            recreate_scope: recreates_nearby(slot).then_some(slot),
            ..Self::new(slot, move_access, skip_empty_destinations)
        }
    }

    fn recreate_destinations(&self, solution: &S, sources: &RuinSources) -> RecreateDestinations
    where
        S: PlanningSolution,
    {
        self.recreate_scope
            .map_or(RecreateDestinations::ALL, |slot| {
                nearby_recreate_destinations(slot, solution, sources)
            })
    }

    pub(super) fn move_from_recipe(
        &self,
        recipe: RuntimeListRecipe<'a, S, V>,
    ) -> RuntimeListMove<'a, S, V, DM, IDM> {
        RuntimeListMove::new(recipe)
    }

    pub(super) fn move_access(&self) -> &'a RuntimeListMoveAccess<S, V> {
        self.move_access
    }

    pub(super) fn skip_empty_destinations(&self) -> bool {
        self.skip_empty_destinations
    }
}

impl<'a, S, V, DM, IDM> fmt::Debug for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    RuntimeListSlot<S, V, DM, IDM>: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeListEmitter")
            .field("move_access", &self.move_access)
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
            access: self.move_access,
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
            access: self.move_access,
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
            access: self.move_access,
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
            access: self.move_access,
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
            access: self.move_access,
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
            access: self.move_access,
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
            access: self.move_access,
            entity,
            cuts: cuts.iter().copied().collect(),
            reconnection: *reconnection,
            variable_id: self.variable_id,
        })
    }
}

impl<'a, S, V, DM, IDM> RuinEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    type Move = RuntimeListMove<'a, S, V, DM, IDM>;

    fn chain_neighbor(
        &self,
        solution: &S,
        from: (usize, usize),
        target: (usize, usize),
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<(f64, usize)> {
        super::recreate_scope::neighbor(self.recreate_scope?, solution, from, target, work)
    }

    fn chain(&self, sources: SmallVec<[(usize, usize); 4]>, widen: bool) -> Option<Self::Move> {
        let plan = crate::heuristic::r#move::list_kernel::GroupRuinPlan {
            removed: SmallVec::from_slice(&sources),
            unit_ends: (1..=sources.len() as u16).collect(),
            bounds: Default::default(),
            eliminate: false,
            widen,
            chain: true,
            skip_empty_destinations: false,
        };
        Some(self.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.move_access(),
            plan,
        }))
    }

    fn eliminate(&self, entity: usize, len: usize, widen: bool) -> Option<Self::Move> {
        let plan = crate::heuristic::r#move::list_kernel::GroupRuinPlan {
            removed: (0..len).map(|pos| (entity, pos)).collect(),
            unit_ends: (1..=u16::try_from(len).ok()?).collect(),
            bounds: Default::default(),
            eliminate: true,
            widen,
            chain: false,
            skip_empty_destinations: false,
        };
        Some(self.move_from_recipe(RuntimeListRecipe::GroupRuin {
            access: self.move_access(),
            plan,
        }))
    }

    fn emit_ruin(&self, solution: &S, entity: usize, indices: SmallVec<[usize; 8]>) -> Self::Move {
        let sources = single_ruin_source(entity, indices);
        let destinations = self.recreate_destinations(solution, &sources);
        self.move_from_recipe(RuntimeListRecipe::Ruin {
            access: self.move_access,
            sources,
            skip_empty_destinations: self.skip_empty_destinations,
            destinations,
        })
    }
}

impl<'a, S, V, DM, IDM> MultiRuinEmitter<S> for RuntimeListEmitter<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn emit_ruin_sources(
        &self,
        solution: &S,
        sources: RuinSources,
        _max_count: usize,
        _max_routes: usize,
        _eligible: impl Fn(usize, usize) -> bool,
    ) -> Option<Self::Move> {
        let destinations = self.recreate_destinations(solution, &sources);
        Some(self.move_from_recipe(RuntimeListRecipe::Ruin {
            access: self.move_access,
            sources,
            skip_empty_destinations: self.skip_empty_destinations,
            destinations,
        }))
    }
}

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
            access: self.move_access,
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
            access: self.move_access,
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
