//! Retained-ID oracle for standalone list selector tests. Compiled search
//! assigns IDs in the enclosing composition, never in the slot union.
use super::*;

impl RuntimeListNeighborhoodStreamState {
    pub(crate) fn pooled_slot_count(&self) -> usize {
        self.slot_positions.len()
    }

    /// Capacity of the slot tables (summed) and of the union table held for
    /// the next open.
    pub(crate) fn pool_capacities(&self) -> (usize, usize) {
        (
            self.slot_positions.iter().map(Vec::capacity).sum(),
            self.discovered.capacity(),
        )
    }

    /// Takes the slot kernels' candidate-ID tables back from a closing
    /// cursor.
    pub(crate) fn reclaim<S, V, DM, IDM>(
        &mut self,
        cursor: &mut RuntimeListNeighborhoodCursor<'_, S, V, DM, IDM>,
    ) where
        S: PlanningSolution + Clone + Send + Sync + 'static,
        S::Score: Score,
        V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
        DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
        IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    {
        // Composed search pulls moves directly. Only retained discovery
        // needs a table per slot, including the dense single-child case.
        if self.slot_positions.is_empty() {
            if !cursor.inner.has_issued_ids() {
                return;
            }
            self.slot_positions.resize_with(self.slot_count, Vec::new);
        }
        self.discovered = cursor.inner.take_discovered_pool();
        for slot in &mut cursor.pending {
            self.slot_positions[slot.index] = std::mem::take(&mut slot.positions);
        }
        for (slot, positions) in cursor
            .inner
            .child_cursors_mut()
            .iter_mut()
            .zip(self.slot_positions.iter_mut())
        {
            if let Some(store) = slot.store_mut() {
                *positions = store.take_position_pool();
            }
        }
    }
}

impl<'a, S, V, DM, IDM> MoveCursor<S, RuntimeListMove<'a, S, V, DM, IDM>>
    for RuntimeListNeighborhoodCursor<'a, S, V, DM, IDM>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    fn next_candidate(&mut self, solution: &S) -> Option<CandidateId> {
        self.prepare(solution, &mut ())?;
        self.inner.next_candidate(solution)
    }

    fn candidate(
        &self,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, RuntimeListMove<'a, S, V, DM, IDM>>> {
        self.inner.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> RuntimeListMove<'a, S, V, DM, IDM> {
        self.inner.take_candidate(id)
    }

    fn next_owned_candidate(&mut self, solution: &S) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        self.prepare(solution, &mut ())?;
        self.inner
            .pull_slot(&mut (), |slot, ()| slot.next_owned_candidate(solution))
    }

    fn next_owned_candidate_matching(
        &mut self,
        solution: &S,
        predicate: for<'b> fn(MoveCandidateRef<'b, S, RuntimeListMove<'a, S, V, DM, IDM>>) -> bool,
    ) -> Option<RuntimeListMove<'a, S, V, DM, IDM>> {
        loop {
            let mov = self.next_owned_candidate(solution)?;
            if predicate(MoveCandidateRef::Borrowed(&mov)) {
                return Some(mov);
            }
        }
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.inner.release_candidate(id)
    }
}
