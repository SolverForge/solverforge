use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_path::move_from_edits;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;

pub(super) struct ValueWindowCursor {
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
    let mut pairs = ValuePairCoordinates::new(&index.values, kind, options);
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
        stop_scan: &mut impl FnMut() -> bool,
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
        stop_scan: &mut impl FnMut() -> bool,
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
        stop_scan: &mut impl FnMut() -> bool,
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
                    if stop_scan() {
                        return None;
                    }
                    let window = &keys[self.start_pos..self.start_pos + self.len];
                    let edits = collect_window_edits(
                        group,
                        solution,
                        state,
                        window.iter().flat_map(|&key| {
                            exchange_buckets(state, key, pair).map(|(rows, to)| (rows, Some(to)))
                        }),
                        stop_scan,
                    )?;
                    self.len += 1;
                    if edits.len() < 2
                        || !state.assignment_feasible_after_edits(group, solution, &edits)
                    {
                        continue;
                    }
                    let scalar_edits = edits
                        .iter()
                        .map(|(entity_index, value)| group.edit(*entity_index, *value))
                        .collect::<Vec<_>>();
                    if let Some(mov) = move_from_edits(group, solution, &scalar_edits, reason) {
                        return Some(mov);
                    }
                }
                self.start_pos += 1;
                self.len = self.min_len;
            }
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
        stop: &mut impl FnMut() -> bool,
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
                    if stop() {
                        return None;
                    }
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    let (source_value, target_value) = pair;
                    let sequence_window =
                        &index.sequence_keys[self.start_pos..self.start_pos + self.len];
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window
                            .iter()
                            .map(|&key| (key, source_value, Some(target_value))),
                        stop,
                    )?;
                    self.len += 1;
                    if edits.len() < 2 {
                        continue;
                    }
                    let direct = state.assignment_feasible_after_edits(group, solution, &edits);
                    if !direct && !state.guide_penalties {
                        continue;
                    }
                    let mut scalar_edits = edits
                        .iter()
                        .map(|(row, value)| group.edit(*row, *value))
                        .collect::<Vec<_>>();
                    if !direct
                        && !super::assignment_path::repair_window(
                            group,
                            solution,
                            state,
                            self.options,
                            &mut scalar_edits,
                            stop,
                        )
                    {
                        continue;
                    }
                    if let Some(mov) = move_from_edits(
                        group,
                        solution,
                        &scalar_edits,
                        "scalar_assignment_value_block_reassignment",
                    ) {
                        return Some(mov);
                    }
                }
                self.start_pos += 1;
                self.len = 2;
            }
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
pub(super) fn window_edits<S: PlanningSolution>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    steps: impl IntoIterator<Item = (usize, usize, Option<usize>)>,
    stop: &mut impl FnMut() -> bool,
) -> Option<Vec<(usize, Option<usize>)>> {
    let buckets = steps
        .into_iter()
        .map(|(key, from, to)| (state.sequence_rows(from, key).unwrap_or_default(), to));
    collect_window_edits(group, solution, state, buckets, stop)
}

fn collect_window_edits<'a, S: PlanningSolution>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    buckets: impl Iterator<Item = (&'a [usize], Option<usize>)>,
    stop: &mut impl FnMut() -> bool,
) -> Option<Vec<(usize, Option<usize>)>> {
    let mut edits = Vec::new();
    let mut scanned = 0;
    let mut advance = || {
        scanned += 1;
        super::assignment_candidate::check_chunk(scanned, stop)
    };
    for (rows, to) in buckets {
        if rows.is_empty() && to.is_none() {
            // Release requires a continuous run.
            return Some(Vec::new());
        }
        for &row in rows {
            let legal = match to {
                Some(_) => group.value_is_legal(solution, row, to),
                None => !state.is_required(row),
            };
            if legal {
                edits.push((row, to));
            }
            advance()?;
        }
        if rows.is_empty() {
            advance()?;
        }
    }
    Some(edits)
}
