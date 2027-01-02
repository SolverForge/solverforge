use super::*;

/// Fills a whole gap in one value's run and returns a separate stretch to the
/// donor. The two stretches may differ in length, so neither a same-key window
/// swap nor a permutation of the current values can express the exchange.
pub(super) struct RunExchangeCursor {
    pairs: ValuePairCoordinates,
    // Both stretches share one row budget. Each occupied key costs at least one row.
    pub(super) limit: usize,
    gap_pos: usize,
    release_pos: usize,
    release_len: usize,
}

impl RunExchangeCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        Self {
            pairs: directed_pairs(options, index),
            limit: options.max_rematch_size,
            gap_pos: 0,
            release_pos: 0,
            release_len: 1,
        }
    }

    pub(super) fn next<'a, S: PlanningSolution>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>> {
        // Two keys are the single-key exchange.
        if self.limit < 3 {
            return None;
        }
        let keys = &index.sequence_keys;
        while let Some((target, source)) = self.pairs.current(&index.values) {
            while self.gap_pos < keys.len() {
                if stop.poll() {
                    return None;
                }
                let first = keys[self.gap_pos];
                if let Some(gap) = self.gap_len(state, target, source, first) {
                    while self.release_pos < keys.len() {
                        let start = keys[self.release_pos];
                        while gap + self.release_len <= self.limit {
                            if stop.poll() {
                                return None;
                            }
                            let len = self.release_len;
                            let Some(last) = start.checked_add(len - 1).filter(|&last| {
                                state.has_value(target, last) && !state.has_value(source, last)
                            }) else {
                                break;
                            };
                            // A stretch touching the gap makes one window,
                            // which the window families already swap.
                            if gap + len == 2 || start == first + gap || last == first - 1 {
                                self.release_len += 1;
                                continue;
                            }
                            let rows: usize = (first..first + gap)
                                .map(|key| state.sequence_members(source, key).len())
                                .chain(
                                    (start..=last)
                                        .map(|key| state.sequence_members(target, key).len()),
                                )
                                .sum();
                            if rows > self.limit {
                                break;
                            }
                            let edits = window_edits(
                                group,
                                solution,
                                state,
                                (first..first + gap)
                                    .map(|key| (key, source, Some(target)))
                                    .chain((start..=last).map(|key| (key, target, Some(source)))),
                                stop,
                            )?;
                            self.release_len += 1;
                            // An illegal row would leave its bucket split
                            // between both values. Move whole buckets only.
                            if edits.len() != rows {
                                continue;
                            }
                            if let Some(mov) = move_from_window(
                                group,
                                solution,
                                state,
                                edits,
                                "scalar_assignment_value_run_gap_swap",
                                &mut stop.probes(),
                            ) {
                                return Some(mov);
                            }
                        }
                        self.release_pos += 1;
                        self.release_len = 1;
                    }
                }
                self.gap_pos += 1;
                self.release_pos = 0;
            }
            self.pairs.advance();
            self.gap_pos = 0;
        }
        None
    }

    // The gap opening at `first`: the target holds both flanks and the source
    // holds every key between them. Leave room for at least one released key.
    fn gap_len(
        &self,
        state: &ScalarAssignmentState,
        target: usize,
        source: usize,
        first: usize,
    ) -> Option<usize> {
        if !state.has_value(target, first.checked_sub(1)?) {
            return None;
        }
        for len in 0..self.limit {
            let key = first.checked_add(len)?;
            if state.has_value(target, key) {
                return (len != 0).then_some(len);
            }
            if !state.has_value(source, key) {
                return None;
            }
        }
        None
    }
}
