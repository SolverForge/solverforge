//! Move projection adapters for the canonical scalar recipe cursor.
//!
//! These adapters only reify an already-selected owned runtime move into an
//! established public move payload. They never inspect a model, invoke a
//! source, rank candidates, or open another scalar cursor.

use crate::heuristic::selector::scalar_neighborhood::spec::RuntimeScalarRecipe;
use solverforge_core::domain::{DynamicScalarVariableSlot, PlanningSolution};
use solverforge_core::score::Score;

use crate::builder::RuntimeScalarSlot;
use crate::heuristic::r#move::{DynamicScalarChangeMove, DynamicScalarSwapMove, Move};
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveCursor,
};

use super::{RuntimeScalarMove, RuntimeScalarNeighborhoodCursor};

/// Candidate-store boundary for a typed move projection. The inner canonical cursor
/// transfers each recipe by ownership, so a selected public candidate remains
/// owned by exactly one outer store.
pub(crate) struct RuntimeScalarFacadeCursor<'a, S, M>
where
    S: PlanningSolution,
    S::Score: Score,
    M: Move<S>,
{
    inner: RuntimeScalarNeighborhoodCursor<'a, S>,
    store: CandidateStore<S, M>,
    emit: fn(RuntimeScalarMove<'a, S>) -> M,
}

impl<'a, S, M> RuntimeScalarFacadeCursor<'a, S, M>
where
    S: PlanningSolution,
    S::Score: Score,
    M: Move<S>,
{
    pub(crate) fn new(
        inner: RuntimeScalarNeighborhoodCursor<'a, S>,
        emit: fn(RuntimeScalarMove<'a, S>) -> M,
    ) -> Self {
        Self {
            inner,
            store: CandidateStore::new(),
            emit,
        }
    }

    fn next_move(&mut self, solution: &S) -> Option<M> {
        self.inner.next_owned_candidate(solution).map(self.emit)
    }
}

impl<S, M> MoveCursor<S, M> for RuntimeScalarFacadeCursor<'_, S, M>
where
    S: PlanningSolution,
    S::Score: Score,
    M: Move<S>,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.next_move(solution).map(|mov| self.store.push(mov))
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> M {
        self.store.take_candidate(id)
    }

    fn next_owned_candidate(&mut self, solution: &S) -> Option<M> {
        self.next_move(solution)
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}

pub(crate) fn emit_dynamic_scalar_change_move<S>(
    runtime_move: RuntimeScalarMove<S>,
) -> DynamicScalarChangeMove<S>
where
    S: PlanningSolution,
{
    match runtime_move.into_recipe() {
        RuntimeScalarRecipe::Change {
            slot: crate::builder::context::scalar_access::ScalarSlotRef::Dynamic(slot),
            entity_index,
            to_value,
        } => DynamicScalarChangeMove::new(slot.clone(), entity_index, to_value),
        _ => panic!("dynamic scalar change facade must only reify change recipes"),
    }
}

pub(crate) fn emit_dynamic_scalar_swap_move<S>(
    runtime_move: RuntimeScalarMove<S>,
) -> DynamicScalarSwapMove<S>
where
    S: PlanningSolution,
{
    match runtime_move.into_recipe() {
        RuntimeScalarRecipe::Swap {
            slot: crate::builder::context::scalar_access::ScalarSlotRef::Dynamic(slot),
            entity_indices: [left_entity_index, right_entity_index],
        } => DynamicScalarSwapMove::new(slot.clone(), left_entity_index, right_entity_index),
        _ => panic!("dynamic scalar swap facade must only reify swap recipes"),
    }
}

pub(crate) fn dynamic_slot<S>(slot: DynamicScalarVariableSlot<S>) -> RuntimeScalarSlot<S> {
    RuntimeScalarSlot::Dynamic(slot)
}
