//! Canonical union child scheduling shared by ordinary and indexed cursors.
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext, StreamSeed};
use solverforge_config::UnionSelectionOrder;

/// The one canonical scheduler for a vector selector union.
///
/// It owns only child-selection state. Candidate storage and ownership remain
/// with the caller's cursors, which lets both ordinary and resource-aware
/// composition cursors use the exact same sequential, round-robin, rotating,
/// and stratified ordering rules.
pub(crate) struct UnionScheduler<'a> {
    current_cursor: usize,
    selection_order: UnionSelectionOrder,
    exhausted: Vec<bool>,
    live_cursor_count: usize,
    cursor_offset: usize,
    cursor_stride: usize,
    seed: StreamSeed,
    random_draw: u64,
    weights: super::UnionWeights<'a>,
    weighted_current: Vec<i128>,
    total_live_weight: u128,
}

impl<'a> UnionScheduler<'a> {
    pub(crate) fn new(
        cursor_count: usize,
        selection_order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: impl Into<super::UnionWeights<'a>>,
    ) -> Self {
        let weights = weights.into();
        assert_eq!(
            weights.len(),
            cursor_count,
            "union weight count must match child count"
        );
        assert!(
            matches!(
                selection_order,
                UnionSelectionOrder::Random | UnionSelectionOrder::StratifiedRandom
            ) || matches!(weights, super::UnionWeights::Equal(_))
                || weights.iter().all(|weight| weight == 1),
            "union weights require random or stratified_random selection order"
        );
        // A singleton has no scheduling choice. Preserve zero-weight exclusion
        // and the usual deferred-turn accounting without per-child scratch.
        let selection_order = if cursor_count == 1 {
            UnionSelectionOrder::Sequential
        } else {
            selection_order
        };
        let exhausted = if selection_order == UnionSelectionOrder::Sequential {
            Vec::new()
        } else {
            weights.iter().map(|weight| weight == 0).collect()
        };
        let live_cursor_count = match &weights {
            super::UnionWeights::Equal(n) => *n,
            super::UnionWeights::Fixed(f) => f.enabled(),
            _ => weights.iter().filter(|&weight| weight != 0).count(),
        };
        let total_live_weight = weights.total();
        let cursor_offset = match selection_order {
            UnionSelectionOrder::RotatingRoundRobin | UnionSelectionOrder::StratifiedRandom => {
                context.random_index(cursor_count, 0xA11C_E5E1_EC70_0001)
            }
            UnionSelectionOrder::Sequential
            | UnionSelectionOrder::RoundRobin
            | UnionSelectionOrder::Random => 0,
        };
        let cursor_stride = match selection_order {
            UnionSelectionOrder::StratifiedRandom => {
                context.random_stride(cursor_count, 0xA11C_E5E1_EC70_0002)
            }
            UnionSelectionOrder::Sequential
            | UnionSelectionOrder::RoundRobin
            | UnionSelectionOrder::RotatingRoundRobin
            | UnionSelectionOrder::Random => 1,
        };
        let current_cursor = match selection_order {
            UnionSelectionOrder::StratifiedRandom => 0,
            _ => cursor_offset,
        };
        Self {
            current_cursor,
            selection_order,
            exhausted,
            live_cursor_count,
            cursor_offset,
            cursor_stride,
            seed: context.stream_seed(),
            random_draw: 0,
            weighted_current: if selection_order == UnionSelectionOrder::StratifiedRandom {
                vec![0; cursor_count]
            } else {
                Vec::new()
            },
            weights,
            total_live_weight,
        }
    }

    #[cfg(test)]
    pub(crate) fn intervals(&self) -> &[u128] {
        match &self.weights {
            super::UnionWeights::Fixed(f) | super::UnionWeights::Promoted { fixed: f, .. } => {
                f.intervals()
            }
            _ => panic!("expected a fixed union"),
        }
    }

    #[cfg(test)]
    pub(super) fn scratch_capacity(&self) -> usize {
        self.exhausted.capacity() + self.weighted_current.capacity()
    }

    /// Selects the next child candidate through the union's canonical order.
    ///
    /// `next_child` is invoked only for a branch the schedule reaches. This
    /// is the reachability boundary used by resource-aware provider cursors:
    /// an unreached union branch cannot pull a callback merely because the
    /// outer union was opened.
    pub(crate) fn next_child(
        &mut self,
        cursor_count: usize,
        mut next_child: impl FnMut(usize) -> Option<CandidateId>,
    ) -> Option<(usize, CandidateId)> {
        self.next_observed(cursor_count, 0, &mut (), |index, _| next_child(index))
    }

    /// Reserve a turn once. A deferred descent must neither mark the child
    /// exhausted nor draw a second time when the next window begins.
    pub(crate) fn next_observed<W: crate::stats::choice::Observe>(
        &mut self,
        count: usize,
        node: usize,
        work: &mut W,
        mut pull: impl FnMut(usize, &mut W) -> Option<CandidateId>,
    ) -> Option<(usize, CandidateId)> {
        Self::next_in(
            self,
            |scheduler| scheduler,
            count,
            node,
            work,
            |_, index, work| pull(index, work),
        )
    }

    /// Borrow the scheduler only to reserve a turn or retire a child. During
    /// descent the whole arena is available, including nested schedulers.
    pub(crate) fn next_in<A, W: crate::stats::choice::Observe>(
        arena: &mut A,
        scheduler: impl Fn(&mut A) -> &mut Self,
        count: usize,
        node: usize,
        work: &mut W,
        mut pull: impl FnMut(&mut A, usize, &mut W) -> Option<CandidateId>,
    ) -> Option<(usize, CandidateId)> {
        let pending = work.ledger().and_then(|w| w.resume[node].take());
        let mut next = pending.or_else(|| scheduler(arena).choose(count, node, work));
        while let Some(index) = next {
            let start = work.ledger().map(|w| w.meter);
            let result = pull(arena, index, work);
            // A cancelled child has not exhausted its stream.
            if result.is_none() && work.stopped() {
                return None;
            }
            if let Some(w) = work.ledger() {
                if w.deferred {
                    w.carried[node].add_since(w.meter, start.unwrap());
                    w.resume[node] = Some(index);
                    return None;
                }
                w.attempt(node, index, result.is_some(), false);
                w.charge(node, index, start.unwrap());
                if result.is_none() {
                    if let Some(Some(policy)) = w.policies.get_mut(node) {
                        // The policy owns the weights and live turns for this step.
                        policy.exhausted(index);
                        next = policy.reserve();
                        continue;
                    }
                }
            }
            if let Some(id) = result {
                return Some((index, id));
            }
            let schedule = scheduler(arena);
            if schedule.selection_order == UnionSelectionOrder::Sequential {
                schedule.current_cursor += 1;
            } else {
                schedule.exhausted[index] = true;
                schedule.live_cursor_count -= 1;
                schedule.total_live_weight -= u128::from(schedule.weights.weight(index));
            }
            next = schedule.choose(count, node, work);
        }
        None
    }

    pub(crate) fn activate(&mut self, node: usize, w: &mut crate::stats::choice::Ledger) {
        if w.protect_effects
            && self.selection_order == UnionSelectionOrder::StratifiedRandom
            && w.policies[node].is_none()
            && (2..=65535).contains(&self.live_cursor_count)
        {
            w.policies[node] = Some(super::productivity::Productivity::from_schedule(
                std::mem::replace(&mut self.weights, super::UnionWeights::Owned(Vec::new())),
                self.cursor_offset,
                self.cursor_stride,
            ));
        }
    }
    #[inline]
    fn choose(
        &mut self,
        count: usize,
        node: usize,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<usize> {
        if let Some(policy) = work
            .ledger()
            .and_then(|w| w.policies.get_mut(node)?.as_mut())
        {
            return policy.reserve();
        }
        self.reserve(count)
    }
    #[inline]
    fn reserve(&mut self, cursor_count: usize) -> Option<usize> {
        match self.selection_order {
            UnionSelectionOrder::Sequential => {
                (self.current_cursor < self.live_cursor_count).then_some(self.current_cursor)
            }
            UnionSelectionOrder::RoundRobin | UnionSelectionOrder::RotatingRoundRobin => {
                if self.live_cursor_count == 0 {
                    return None;
                }
                loop {
                    let cursor_index = self.current_cursor % cursor_count;
                    self.current_cursor = (self.current_cursor + 1) % cursor_count;
                    if self.exhausted[cursor_index] {
                        continue;
                    }
                    return Some(cursor_index);
                }
            }
            UnionSelectionOrder::Random => {
                if self.live_cursor_count > 0 {
                    let salt = 0xA11C_E5E1_EC70_1000_u64.wrapping_add(self.random_draw);
                    let low = self.seed.random_seed(salt);
                    // Keep the seeded sequence for ordinary totals. A wider interval
                    // needs a second word or its last children may never be drawn.
                    let draw = if let Ok(total) = u64::try_from(self.total_live_weight) {
                        u128::from(low % total)
                    } else {
                        let high = self.seed.random_seed(salt ^ (1 << 63));
                        (u128::from(high) << 64 | u128::from(low)) % self.total_live_weight
                    };
                    self.random_draw = self.random_draw.wrapping_add(1);
                    if let super::UnionWeights::Fixed(f) = &self.weights {
                        if self.live_cursor_count == f.enabled() {
                            return Some(f.ends.partition_point(|&end| end <= draw));
                        }
                    }
                    let mut cumulative = 0;
                    let cursor_index = self
                        .weights
                        .iter()
                        .enumerate()
                        .find_map(|(index, weight)| {
                            if self.exhausted[index] {
                                return None;
                            }
                            cumulative += u128::from(weight);
                            (draw < cumulative).then_some(index)
                        })
                        .expect("random union live weights must select one child");
                    return Some(cursor_index);
                }
                None
            }
            UnionSelectionOrder::StratifiedRandom => {
                if self.live_cursor_count > 0 {
                    let mut selected = None;
                    let mut selected_weight = i128::MIN;
                    for position in 0..cursor_count {
                        let cursor_index =
                            (self.cursor_offset + position * self.cursor_stride) % cursor_count;
                        if self.exhausted[cursor_index] {
                            continue;
                        }
                        self.weighted_current[cursor_index] +=
                            i128::from(self.weights.weight(cursor_index));
                        if self.weighted_current[cursor_index] > selected_weight {
                            selected = Some(cursor_index);
                            selected_weight = self.weighted_current[cursor_index];
                        }
                    }
                    let cursor_index = selected
                        .expect("stratified union live-child count must match exhaustion state");
                    self.weighted_current[cursor_index] -= self.total_live_weight as i128;
                    return Some(cursor_index);
                }
                None
            }
        }
    }
}
