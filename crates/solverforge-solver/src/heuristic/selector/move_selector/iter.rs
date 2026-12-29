use solverforge_config::SelectionOrder;

/// Iterator over the owned moves of a cursor, against a fixed solution.
pub struct MoveSelectorIter<'a, S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    cursor: C,
    solution: &'a S,
    _phantom: PhantomData<fn() -> M>,
}

impl<'a, S, M, C> MoveSelectorIter<'a, S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    fn new(cursor: C, solution: &'a S) -> Self {
        Self {
            cursor,
            solution,
            _phantom: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchBias {
    Ordinary,
    Focus(usize, usize),
    Broaden,
    Escape,
}

/// Per-step parameters a move stream is opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveStreamContext {
    pub(crate) committed_generation: Option<std::num::NonZeroU64>,
    step_index: u64,
    step_seed: u64,
    accepted_count_limit: Option<usize>,
    selection_order: SelectionOrder,
    requires_move_signatures: bool,
    pub(crate) adaptive_defaults: bool,
    pub(crate) bias: SearchBias,
}

impl MoveStreamContext {
    pub(crate) fn escape(self) -> bool {
        self.adaptive_defaults && self.bias == SearchBias::Escape
    }
    pub(crate) fn nearby_rank(self, offset: usize, len: usize) -> usize {
        if self.adaptive_defaults && matches!(self.bias, SearchBias::Broaden | SearchBias::Escape) {
            len - 1 - offset
        } else {
            offset
        }
    }
    pub(crate) fn focused_source(self, descriptor: usize, entities: &[usize]) -> usize {
        match self.bias {
            SearchBias::Focus(d, row) if self.adaptive_defaults && d == descriptor => {
                entities.iter().position(|&e| e == row).unwrap_or(0)
            }
            _ => 0,
        }
    }
    /// Creates a context with `SelectionOrder::Original` order.
    pub const fn new(step_index: u64, step_seed: u64, accepted_count_limit: Option<usize>) -> Self {
        Self {
            committed_generation: None,
            step_index,
            step_seed,
            accepted_count_limit,
            selection_order: SelectionOrder::Original,
            requires_move_signatures: true,
            adaptive_defaults: false,
            bias: SearchBias::Ordinary,
        }
    }

    pub(crate) fn at_generation(mut self, generation: u64) -> Self {
        self.committed_generation = std::num::NonZeroU64::new(generation.wrapping_add(1));
        self
    }

    pub(crate) fn with_adaptive_defaults(mut self, enabled: bool) -> Self {
        self.adaptive_defaults = enabled;
        if !enabled {
            self.bias = SearchBias::Ordinary;
        }
        self
    }

    pub(crate) fn preview(mut self) -> Self {
        self.committed_generation = None;
        self.adaptive_defaults = false;
        self.bias = SearchBias::Ordinary;
        self
    }

    pub(crate) const fn with_move_signatures(mut self, required: bool) -> Self {
        self.requires_move_signatures = required;
        self
    }

    pub(crate) const fn requires_move_signatures(self) -> bool {
        self.requires_move_signatures
    }

    /// Sets the selection order.
    pub const fn with_selection_order(mut self, selection_order: SelectionOrder) -> Self {
        self.selection_order = selection_order;
        self
    }

    /// The selection order.
    pub const fn selection_order(self) -> SelectionOrder {
        self.selection_order
    }

    /// Index of the step opening the stream.
    pub const fn step_index(self) -> u64 {
        self.step_index
    }

    /// Seed drawn for this step.
    pub const fn step_seed(self) -> u64 {
        self.step_seed
    }

    /// The forager's accepted-count limit; `None` means no limit.
    pub const fn accepted_count_limit(self) -> Option<usize> {
        self.accepted_count_limit
    }

    /// Seeded starting offset in `0..len` for a source salted by `salt`; 0 in
    /// original order or when `len <= 1`.
    pub fn start_offset(self, len: usize, salt: u64) -> usize {
        if len <= 1 {
            return 0;
        }
        if self.is_canonical() {
            return 0;
        }
        (self.mixed_seed(salt) as usize) % len
    }

    /// Seeded stride coprime with `len`, so a strided walk visits every index;
    /// 1 in original order or when `len <= 1`.
    pub fn stride(self, len: usize, salt: u64) -> usize {
        if len <= 1 {
            return 1;
        }
        if self.is_canonical() {
            return 1;
        }
        let mut stride = (self.mixed_seed(salt) as usize % (len - 1)) + 1;
        while gcd(stride, len) != 1 {
            stride = if stride == len - 1 { 1 } else { stride + 1 };
        }
        stride
    }

    /// Seed derived from the step seed and `salt`; 0 in original order.
    pub fn offset_seed(self, salt: u64) -> usize {
        if self.is_canonical() {
            return 0;
        }
        self.mixed_seed(salt) as usize
    }

    pub(crate) fn random_index(self, len: usize, salt: u64) -> usize {
        if len <= 1 {
            return 0;
        }
        (self.mixed_seed(salt) as usize) % len
    }

    pub(crate) fn random_stride(self, len: usize, salt: u64) -> usize {
        if len <= 1 {
            return 1;
        }
        let mut stride = (self.mixed_seed(salt) as usize % (len - 1)) + 1;
        while gcd(stride, len) != 1 {
            stride = if stride == len - 1 { 1 } else { stride + 1 };
        }
        stride
    }

    pub(crate) fn random_seed(self, salt: u64) -> u64 {
        self.mixed_seed(salt)
    }

    pub(crate) fn selection_index(self, offset: usize, len: usize, salt: u64) -> usize {
        debug_assert!(offset < len);
        match self.selection_order {
            SelectionOrder::Original | SelectionOrder::Sorted | SelectionOrder::Probabilistic => {
                offset
            }
            SelectionOrder::Random => self.random_index(
                len,
                salt ^ (offset as u64).wrapping_mul(0xD1B5_4A32_D192_ED03),
            ),
            SelectionOrder::Shuffled => self.source_permutation(len, salt).index(offset),
        }
    }

    /// The seeded source permutation of `len` items for `salt`, resolved once
    /// so a loop over the items pays one multiply-add per index instead of
    /// re-deriving the start and the coprime stride. Identity in canonical
    /// orders.
    #[inline]
    pub(crate) fn source_permutation(self, len: usize, salt: u64) -> SourcePermutation {
        if self.is_canonical() {
            return SourcePermutation::IDENTITY;
        }
        SourcePermutation {
            start: self.random_index(len, salt),
            stride: self.random_stride(len, salt ^ 0xA24B_AED4_963E_E407),
            len,
            identity: false,
        }
    }

    pub(crate) fn apply_selection_order<T: Clone>(self, values: &mut [T], salt: u64) {
        let len = values.len();
        if self.is_canonical() || len < 2 {
            return;
        }
        if matches!(self.selection_order, SelectionOrder::Shuffled) {
            self.apply_selection_order_without_replacement(values, salt);
            return;
        }
        // Random draws may repeat. Fill destinations whose original payload is
        // no longer needed, moving the last use and cloning only extra draws.
        let mut draws = vec![(0usize, 0usize); len];
        for dst in 0..len {
            let src = self.selection_index(dst, len, salt);
            draws[dst].0 = src;
            draws[src].1 += 1;
        }
        for start in 0..len {
            let mut dst = start;
            while draws[dst].1 == 0 && draws[dst].0 != dst {
                let src = draws[dst].0;
                draws[dst].0 = dst;
                draws[src].1 -= 1;
                if draws[src].1 != 0 {
                    values[dst] = values[src].clone();
                    break;
                }
                values.swap(dst, src);
                dst = src;
            }
        }
        // Remaining draws form disjoint permutation cycles.
        for start in 0..len {
            let mut dst = start;
            while draws[dst].0 != start {
                let src = std::mem::replace(&mut draws[dst].0, dst);
                values.swap(dst, src);
                dst = src;
            }
            draws[dst].0 = dst;
        }
    }

    /// In-place gather for position/value slices without the canonical copy:
    /// the seeded permutation is walked as one rotation per cycle over the
    /// slice. The resulting order is exactly the `apply_selection_order`
    /// rotation.
    #[cfg(test)]
    pub(crate) fn apply_selection_order_usize(self, values: &mut [usize], salt: u64) {
        if self.is_canonical() {
            return;
        }
        let len = values.len();
        if len <= 1 {
            return;
        }
        if !matches!(self.selection_order, SelectionOrder::Shuffled) {
            // Random selects coordinates WITH REPLACEMENT, so the gather is
            // not a permutation and must read a fixed source snapshot.
            let canonical = values.to_vec();
            for (offset, value) in values.iter_mut().enumerate() {
                *value = canonical[self.selection_index(offset, len, salt)];
            }
            return;
        }
        // Shuffled is a source permutation: the gather new[i] = old[sel(i)]
        // applies by cycling along the inverse chain new[inv[j]] = old[j].
        let mut inverse = vec![0usize; len];
        for offset in 0..len {
            inverse[self.selection_index(offset, len, salt)] = offset;
        }
        let mut visited = vec![false; len];
        for start in 0..len {
            if visited[start] {
                continue;
            }
            let mut i = start;
            let mut carry = values[start];
            loop {
                visited[i] = true;
                let destination = inverse[i];
                let taken = std::mem::replace(&mut values[destination], carry);
                carry = taken;
                i = destination;
                if visited[i] {
                    break;
                }
            }
        }
    }

    pub(crate) fn apply_selection_order_without_replacement<T>(self, values: &mut [T], salt: u64) {
        if self.is_canonical() || values.len() < 2 {
            return;
        }
        let permutation = self.source_permutation(values.len(), salt);
        let mut visited = vec![false; values.len()];
        for start in 0..values.len() {
            if visited[start] {
                continue;
            }
            let mut dst = start;
            loop {
                visited[dst] = true;
                let src = permutation.index(dst);
                if src == start {
                    break;
                }
                values.swap(dst, src);
                dst = src;
            }
        }
    }

    pub(crate) const fn is_canonical(self) -> bool {
        matches!(
            self.selection_order,
            SelectionOrder::Original | SelectionOrder::Sorted | SelectionOrder::Probabilistic
        )
    }

    fn mixed_seed(self, salt: u64) -> u64 {
        self.stream_seed().random_seed(salt)
    }

    pub(crate) fn stream_seed(self) -> StreamSeed {
        StreamSeed(self.step_seed ^ self.step_index.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }
}

/// The part of the step context needed for subsequent salted draws.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamSeed(u64);

impl StreamSeed {
    pub(crate) fn random_seed(self, salt: u64) -> u64 {
        splitmix64(self.0 ^ salt)
    }
}

impl Default for MoveStreamContext {
    fn default() -> Self {
        Self::new(0, 0, None)
    }
}

/// A seeded source permutation: `index(offset)` is the source position at
/// `offset`, `(start + offset * stride) % len` with a stride coprime to `len`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SourcePermutation {
    start: usize,
    stride: usize,
    len: usize,
    identity: bool,
}

impl SourcePermutation {
    const IDENTITY: Self = Self {
        start: 0,
        stride: 1,
        len: 0,
        identity: true,
    };

    #[inline]
    pub(crate) fn index(self, offset: usize) -> usize {
        if self.identity {
            offset
        } else {
            (self.start + offset * self.stride) % self.len
        }
    }
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn gcd(mut left: usize, mut right: usize) -> usize {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

impl<'a, S, M, C> Iterator for MoveSelectorIter<'a, S, M, C>
where
    S: PlanningSolution,
    M: Move<S>,
    C: MoveCursor<S, M>,
{
    type Item = M;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        self.cursor.next_owned_candidate(self.solution)
    }
}

/// A zero-erasure move selector that yields stable candidate indices plus borrowable
/// move views. Ownership is transferred only via `take_candidate`.
pub trait MoveSelector<S: PlanningSolution, M: Move<S>>: Send + Debug {
    /// The cursor type this selector opens.
    type Cursor<'a>: MoveCursor<S, M> + 'a
    where
        Self: 'a;

    /// Opens a cursor over the current working solution.
    fn open_cursor<'a, D: Director<S>>(&'a self, score_director: &D) -> Self::Cursor<'a>;

    /// Opens a cursor with per-step context; ignores the context by default.
    fn open_cursor_with_context<'a, D: Director<S>>(
        &'a self,
        score_director: &D,
        _context: MoveStreamContext,
    ) -> Self::Cursor<'a> {
        self.open_cursor(score_director)
    }

    /// Validates director-dependent selector configuration without producing candidates.
    ///
    /// Composite selectors call this before deferring a child cursor so deterministic
    /// configuration errors retain their cursor-open timing.
    fn validate_cursor<D: Director<S>>(&self, _score_director: &D) {}

    /// Iterates the owned moves of a fresh cursor.
    fn iter_moves<'a, 'd, D: Director<S>>(
        &'a self,
        score_director: &'d D,
    ) -> MoveSelectorIter<'d, S, M, Self::Cursor<'a>> {
        MoveSelectorIter::new(
            self.open_cursor(score_director),
            score_director.working_solution(),
        )
    }

    /// Size of the neighborhood for the current working solution.
    fn size<D: Director<S>>(&self, score_director: &D) -> usize;

    /// Whether the selector never runs out of candidates; `false` by default.
    fn is_never_ending(&self) -> bool {
        false
    }
}
