use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use super::move_build::move_from_edits;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use std::collections::VecDeque;

pub(super) struct ValueWindowCursor {
    legality: WindowLegality,
    pairs: ValuePairCoordinates,
    start_pos: usize,
    len: usize,
    min_len: usize,
    max_len: usize,
}

pub(super) struct ValueLongWindowCursor(ValueWindowCursor);

#[path = "assignment_run_bridge.rs"]
mod run_bridge;

pub(super) struct ValueBlockReassignmentCursor {
    bridge_checked: bool,
    options: ScalarAssignmentMoveOptions,
    legality: WindowLegality,
    pairs: ValuePairCoordinates,
    start_pos: usize,
    len: usize,
    max_len: usize,
}

fn window_pairs(
    index: &AssignedValueSequenceIndex,
    kind: ValuePairKind,
    options: ScalarAssignmentMoveOptions,
) -> ValuePairCoordinates {
    let mut pairs = ValuePairCoordinates::new(index.values.len(), kind, options);
    if let Some(target) = index.target {
        pairs.start_at_target(&index.values, target);
    }
    pairs
}

impl ValueLongWindowCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let base_len = options
            .max_rematch_size
            .min(index.sequence_keys.len())
            .max(options.max_depth.max(2));
        Self(ValueWindowCursor::with_lengths(
            options, index, base_len, base_len,
        ))
    }

    pub(super) fn next<'a, S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        self.0.next_swap(
            index,
            group,
            solution,
            state,
            stop_scan,
            "scalar_assignment_value_long_window_swap",
        )
    }
}

impl ValueWindowCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let max_len = options
            .max_depth
            .max(3)
            .min(index.sequence_keys.len())
            .max(2);
        Self::with_lengths(options, index, 2, max_len)
    }

    fn with_lengths(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
        min_len: usize,
        max_len: usize,
    ) -> Self {
        Self {
            legality: WindowLegality::default(),
            pairs: window_pairs(index, ValuePairKind::Unordered, options),
            start_pos: 0,
            len: min_len,
            min_len,
            max_len,
        }
    }

    pub(super) fn next<'a, S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        self.next_swap(
            index,
            group,
            solution,
            state,
            stop_scan,
            "scalar_assignment_value_window_swap",
        )
    }

    fn next_swap<'a, S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
        reason: &'static str,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        let keys = &index.sequence_keys;
        if self.min_len > keys.len() {
            return None;
        }
        while let Some(pair) = self.pairs.current(&index.values) {
            while self.start_pos <= keys.len() - self.min_len {
                while self.len <= self.max_len.min(keys.len() - self.start_pos) {
                    if stop_scan.poll() {
                        return None;
                    }
                    let window = keys.window(self.start_pos, self.len);
                    let edits = self.legality.collect(
                        group,
                        solution,
                        2,
                        window.flat_map(|key| exchange_buckets(state, key, pair)),
                        stop_scan,
                    )?;
                    let feasible = edits.len() >= 2
                        && state.window_feasible(group, solution, &edits, stop_scan)?;
                    self.len += 1;
                    if feasible {
                        return Some(CompoundScalarMove::new(reason, edits));
                    }
                }
                self.legality.slide();
                self.start_pos += 1;
                self.len = self.min_len;
            }
            self.legality.masks.clear();
            self.pairs.advance();
            self.start_pos = 0;
        }
        None
    }
}

impl ValueBlockReassignmentCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let max_len = options
            .max_depth
            .max(2)
            .min(index.sequence_keys.len())
            .max(2);
        Self {
            options,
            bridge_checked: false,
            legality: WindowLegality::default(),
            pairs: window_pairs(index, ValuePairKind::Directed, options),
            start_pos: 0,
            len: 2,
            max_len,
        }
    }

    pub(super) fn next<'a, S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        if state.guide_penalties && !self.bridge_checked {
            let bridge = self.run_bridge(index, group, solution, state, stop)?;
            self.bridge_checked = true;
            if bridge.is_some() {
                return bridge;
            }
        }
        while let Some(pair) = self.pairs.current(&index.values) {
            while self.start_pos < index.sequence_keys.len() {
                while self.len <= self.max_len {
                    if stop.poll() {
                        return None;
                    }
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    let (source_value, target_value) = pair;
                    let sequence_window = index.sequence_keys.window(self.start_pos, self.len);
                    let mut edits = self.legality.collect(
                        group,
                        solution,
                        1,
                        sequence_window.map(|key| {
                            (
                                state.sequence_rows(source_value, key).unwrap_or_default(),
                                target_value,
                            )
                        }),
                        stop,
                    )?;
                    let feasible = edits.len() >= 2
                        && (state.window_feasible(group, solution, &edits, stop)?
                            || (state.guide_penalties
                                && super::assignment_path::repair_window(
                                    group,
                                    solution,
                                    state,
                                    self.options,
                                    &mut edits,
                                    stop,
                                )?));
                    self.len += 1;
                    if feasible {
                        return Some(CompoundScalarMove::new(
                            "scalar_assignment_value_block_reassignment",
                            edits,
                        ));
                    }
                }
                self.legality.slide();
                self.start_pos += 1;
                self.len = 2;
            }
            self.legality.masks.clear();
            self.pairs.advance();
            self.start_pos = 0;
            self.len = 2;
        }
        None
    }
}

// Read both sides from the same committed membership, in pair order.
pub(super) fn exchange_buckets(
    state: &ScalarAssignmentState,
    key: usize,
    (a, b): (usize, usize),
) -> impl Iterator<Item = (&[usize], usize)> {
    [(a, b), (b, a)]
        .into_iter()
        .map(move |(from, to)| (state.sequence_rows(from, key).unwrap_or_default(), to))
}

// A sequence key is not a bound on the number of rows. A single value can
// cover an entire bucket. Count missing buckets too, for sparse windows.
// Each row belongs to exactly one (value, key) and each source is visited
// once, so the index itself supplies uniqueness in traversal order.
pub(super) fn window_edits<'g, S: PlanningSolution>(
    group: &'g ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    steps: impl IntoIterator<Item = (usize, usize, Option<usize>)>,
    stop: &mut impl Discovery,
) -> Option<Vec<CompoundScalarEdit<'g, S>>> {
    let buckets = steps
        .into_iter()
        .map(|(key, from, to)| (state.sequence_rows(from, key).unwrap_or_default(), to));

    let mut edits = Vec::new();
    let mut scanned = 0;
    for (rows, to) in buckets {
        if rows.is_empty() && to.is_none() {
            // Release requires a continuous run.
            return Some(Vec::new());
        }
        for &row in rows {
            let legal = match to {
                Some(_) => stop.probes().legal(group, solution, row, to),
                None => !state.is_required(row),
            };
            if legal {
                edits.push(group.target().compound_edit(row, to));
            }
            scanned += 1;
            super::assignment_candidate::check_chunk(scanned, stop)?;
        }
        if rows.is_empty() {
            scanned += 1;
            super::assignment_candidate::check_chunk(scanned, stop)?;
        }
    }
    Some(edits)
}

// Growing and sliding windows visit the same committed buckets in the same
// order. Retain only the domain verdicts for the overlap, never rows or edits.
// Both ordinary and repaired moves pass the final overlay's legality check.
#[derive(Default)]
struct WindowLegality {
    masks: VecDeque<u64>,
    first_key_masks: usize,
}

impl WindowLegality {
    fn slide(&mut self) {
        self.masks.drain(..self.first_key_masks);
        self.first_key_masks = 0;
    }

    fn collect<'a, 'g, S: PlanningSolution>(
        &mut self,
        group: &'g ScalarAssignmentBinding<S>,
        solution: &S,
        buckets_per_key: usize,
        buckets: impl Iterator<Item = (&'a [usize], usize)>,
        stop: &mut impl Discovery,
    ) -> Option<Vec<CompoundScalarEdit<'g, S>>> {
        use crate::phase::control::GENERATION_POLL_INTERVAL as INTERVAL;
        let mut edits = Vec::new();
        let mut remaining = INTERVAL;
        let mut pos = 0;
        for (i, (rows, to)) in buckets.enumerate() {
            if rows.is_empty() {
                remaining -= 1;
            }
            for chunk in rows.chunks(64.min(INTERVAL)) {
                if chunk.len() > remaining {
                    if stop.poll() {
                        return None;
                    }
                    remaining = INTERVAL;
                }
                remaining -= chunk.len();
                if pos == self.masks.len() {
                    let mut mask = 0u64;
                    for (bit, &row) in chunk.iter().enumerate() {
                        if stop.probes().legal(group, solution, row, Some(to)) {
                            mask |= 1 << bit;
                        }
                    }
                    self.masks.push_back(mask);
                }
                let mut mask = self.masks[pos];
                while mask != 0 {
                    let row = chunk[mask.trailing_zeros() as usize];
                    edits.push(group.target().compound_edit(row, Some(to)));
                    mask &= mask - 1;
                }
                pos += 1;
            }
            if remaining == 0 {
                if stop.poll() {
                    return None;
                }
                remaining = INTERVAL;
            }
            if i + 1 == buckets_per_key {
                self.first_key_masks = pos;
            }
        }
        Some(edits)
    }
}

#[cfg(test)]
mod tests;
