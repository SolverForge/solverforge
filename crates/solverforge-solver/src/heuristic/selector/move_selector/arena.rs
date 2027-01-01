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

/// `position` in ID order indexes `id_at_position` in payload order.
/// The live prefix mirrors the moves; the tail holds removed IDs until
/// compaction. The two columns share one allocation, not an ordering.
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
        let position = self.live.len();
        if self.positions.len() >= 2 * position {
            self.compact_index();
        }
        let end = self.positions.len();
        let id = CandidateId::new(self.first_id + end);
        // If a retired ID occupies the new live slot, park it at the end
        // so older IDs remain searchable without shifting payloads.
        let tail = if position < end {
            let retired = self.positions[position].id_at_position;
            let offset = self.offset(retired).expect("retired ID stays indexed");
            self.positions[offset].position = end;
            self.positions[position].id_at_position = id;
            retired
        } else {
            id
        };
        self.positions.push(CandidatePosition {
            position,
            id_at_position: tail,
        });
        id
    }

    fn compact_index(&mut self) {
        let live = self.live.len();
        let mut kept = 0;
        for i in 0..self.positions.len() {
            let position = self.positions[i].position;
            if position < live {
                self.positions[kept].position = position;
                kept += 1;
            }
        }
        debug_assert_eq!(kept, live);
        self.first_id += self.positions.len() - kept;
        self.positions.truncate(kept);
    }

    fn offset(&self, id: CandidateId) -> Option<usize> {
        // New IDs form a dense suffix. Only pre-compaction survivors can
        // lie to the right of their predicted offset in the sorted index.
        let offset = id.index().saturating_sub(self.first_id);
        let entry = self.positions.get(offset)?;
        if self.positions[entry.position].id_at_position == id {
            return Some(offset);
        }
        self.positions
            .binary_search_by_key(&id.index(), |entry| {
                self.positions[entry.position].id_at_position.index()
            })
            .ok()
    }

    fn position(&self, id: CandidateId) -> Option<usize> {
        if self.positions.is_empty() {
            return (id.index() == self.first_id && !self.live.is_empty()).then_some(0);
        }
        let position = self.positions[self.offset(id)?].position;
        (position < self.live.len()).then_some(position)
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
        self.get(id).map(MoveCandidateRef::Borrowed)
    }

    pub(crate) fn get(&self, id: CandidateId) -> Option<&M> {
        self.live.get(self.position(id)?)
    }

    pub(crate) fn get_mut(&mut self, id: CandidateId) -> Option<&mut M> {
        let position = self.position(id)?;
        self.live.get_mut(position)
    }

    fn unlink(&mut self, id: CandidateId) -> Option<usize> {
        if self.live.len() == 1 {
            let position = self.position(id)?;
            self.first_id = self.len();
            self.positions.clear();
            return Some(position);
        }
        let offset = self.offset(id)?;
        let position = self.positions[offset].position;
        if position >= self.live.len() {
            return None;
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
        let last = self.live.len() - 1;
        if position != last {
            let moved = self.positions[last].id_at_position;
            let moved_offset = self.offset(moved).expect("live ID stays indexed");
            self.positions[moved_offset].position = position;
            self.positions[offset].position = last;
            self.positions[position].id_at_position = moved;
            self.positions[last].id_at_position = id;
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
            if self.store.get(id).is_some() {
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
