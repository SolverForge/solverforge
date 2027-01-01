pub(crate) struct CandidateStore<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    // IDs never restart when the live set drains. A single streamed move
    // is always at slot zero and needs no position table.
    first_id: usize,
    positions: Vec<CandidatePosition>,
    live: Vec<M>,
    _phantom: PhantomData<fn() -> S>,
}

/// IDs after first_id map directly to offsets. Slot zero can hold an older
/// survivor, identified by its reverse mapping. Removed offsets use usize::MAX.
/// Only the live prefix needs reverse mappings for swap removal.
pub(crate) struct CandidatePosition {
    position: usize,
    id_at_position: CandidateId,
}

impl<S, M> CandidateStore<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    pub(crate) fn new() -> Self {
        Self {
            first_id: 0,
            positions: Vec::new(),
            live: Vec::new(),
            _phantom: PhantomData,
        }
    }

    /// Drops every stored candidate while retaining both backing
    /// capacities, so a reused store does not re-grow its vectors.
    pub(crate) fn reset(&mut self) {
        self.positions.clear();
        self.live.clear();
        self.first_id = 0;
    }

    /// A store whose candidate-ID table reuses `positions`' capacity, so a
    /// cursor reopened every step does not re-grow the table.
    pub(crate) fn with_position_pool(mut positions: Vec<CandidatePosition>) -> Self {
        positions.clear();
        Self {
            first_id: 0,
            positions,
            live: Vec::new(),
            _phantom: PhantomData,
        }
    }

    /// Hands the candidate-ID table back, emptied, for the next open.
    pub(crate) fn take_position_pool(&mut self) -> Vec<CandidatePosition> {
        let mut positions = std::mem::take(&mut self.positions);
        positions.clear();
        positions
    }

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            first_id: 0,
            positions: Vec::with_capacity(capacity),
            live: Vec::with_capacity(capacity),
            _phantom: PhantomData,
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, mov: M) -> CandidateId {
        let id = if self.live.is_empty() {
            CandidateId::new(self.first_id)
        } else {
            self.index_overlap()
        };
        self.live.push(mov);
        id
    }

    fn index_overlap(&mut self) -> CandidateId {
        if self.positions.is_empty() {
            self.positions.push(CandidatePosition {
                position: 0,
                id_at_position: CandidateId::new(self.first_id),
            });
        }
        let id = CandidateId::new(self.first_id + self.positions.len());
        let position = self.live.len();
        self.positions.push(CandidatePosition {
            position,
            id_at_position: id,
        });
        self.positions[position].id_at_position = id;
        id
    }

    fn position(&self, id: CandidateId) -> Option<usize> {
        if self.positions.is_empty() {
            return (id.index() == self.first_id && !self.live.is_empty()).then_some(0);
        }
        let offset = id.index().saturating_sub(self.first_id);
        let entry = self.positions.get(offset)?;
        if offset == 0 && entry.id_at_position != id {
            return None;
        }
        (entry.position < self.live.len()).then_some(entry.position)
    }

    #[cfg(test)]
    pub(crate) fn extend<I>(&mut self, iter: I)
    where
        I: IntoIterator<Item = M>,
    {
        for mov in iter {
            self.push(mov);
        }
    }

    pub(crate) fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        let position = self.position(id)?;
        self.live.get(position).map(MoveCandidateRef::Borrowed)
    }

    pub(crate) fn get_mut(&mut self, id: CandidateId) -> Option<&mut M> {
        let position = self.position(id)?;
        self.live.get_mut(position)
    }

    fn unlink(&mut self, id: CandidateId) -> Option<usize> {
        let position = self.position(id)?;
        if self.live.len() == 1 {
            self.first_id = self.len();
            self.positions.clear();
            return Some(position);
        }
        if self.live.len() == 2 {
            // After swap removal the sole survivor occupies slot zero. Slide
            // the index past all rejected IDs, preserving the next issued ID.
            let survivor = self.positions[1 - position].id_at_position;
            self.first_id += self.positions.len() - 1;
            self.positions.truncate(1);
            self.positions[0] = CandidatePosition {
                position: 0,
                id_at_position: survivor,
            };
            return Some(position);
        }
        self.positions[id.index().saturating_sub(self.first_id)].position = usize::MAX;
        debug_assert_eq!(self.positions[position].id_at_position, id);
        let last = self.live.len() - 1;
        if position != last {
            let moved = self.positions[last].id_at_position;
            self.positions[position].id_at_position = moved;
            self.positions[moved.index() - self.first_id].position = position;
        }
        Some(position)
    }

    pub(crate) fn take_candidate(&mut self, id: CandidateId) -> M {
        let position = self
            .unlink(id)
            .expect("move cursor candidate id must remain valid");
        self.live.swap_remove(position)
    }

    pub(crate) fn release_candidate(&mut self, id: CandidateId) -> bool {
        let Some(position) = self.unlink(id) else {
            return false;
        };
        // Drop the just-evaluated candidate in place on the common path.
        if position + 1 == self.live.len() {
            self.live.truncate(position);
        } else {
            drop(self.live.swap_remove(position));
        }
        true
    }

    pub(crate) fn len(&self) -> usize {
        self.first_id + self.positions.len().max(self.live.len())
    }
}

impl<S, M> Default for CandidateStore<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct ArenaMoveCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    store: CandidateStore<S, M>,
    next_index: usize,
}

impl<S, M> ArenaMoveCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    pub(crate) fn new() -> Self {
        Self {
            store: CandidateStore::new(),
            next_index: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_moves<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = M>,
    {
        let mut cursor = Self::new();
        cursor.extend(iter);
        cursor
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, mov: M) -> CandidateId {
        self.store.push(mov)
    }

    #[cfg(test)]
    pub(crate) fn extend<I>(&mut self, iter: I)
    where
        I: IntoIterator<Item = M>,
    {
        self.store.extend(iter);
    }
}

impl<S, M> Default for ArenaMoveCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<S, M> Debug for ArenaMoveCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S> + Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArenaMoveCursor")
            .field("move_count", &self.store.len())
            .field("next_index", &self.next_index)
            .finish()
    }
}

impl<S, M> MoveCursor<S, M> for ArenaMoveCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    fn next_candidate(&mut self, _solution: &S) -> Option<CandidateId> {
        while self.next_index < self.store.len() {
            let id = CandidateId::new(self.next_index);
            self.next_index += 1;
            if self.store.candidate(id).is_some() {
                return Some(id);
            }
        }
        None
    }

    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        self.store.candidate(id)
    }

    fn take_candidate(&mut self, id: CandidateId) -> M {
        self.store.take_candidate(id)
    }

    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.store.release_candidate(id)
    }
}
