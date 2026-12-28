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
    max_len: usize,
}

pub(super) struct ValueLongWindowCursor {
    pairs: ValuePairCoordinates,
    length_pos: usize,
    start_pos: usize,
    lengths: Vec<usize>,
}

pub(super) struct ValueBlockReassignmentCursor {
    options: ScalarAssignmentMoveOptions,
    pairs: ValuePairCoordinates,
    start_pos: usize,
    len: usize,
    max_len: usize,
}

impl ValueLongWindowCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let mut pairs = ValuePairCoordinates::new(&index.values, ValuePairKind::Unordered, options);
        if let Some(target) = index.target {
            pairs.start_at_target(&index.values, target);
        }

        let base_len = options
            .max_rematch_size
            .min(index.sequence_keys.len())
            .max(options.max_depth.max(2));
        let lengths = vec![base_len];
        Self {
            pairs,
            length_pos: 0,
            start_pos: 0,
            lengths,
        }
    }

    pub(super) fn next<S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        if self.lengths[0] > index.sequence_keys.len() {
            return None;
        }
        while let Some(pair) = self.pairs.current(&index.values) {
            while self.length_pos < self.lengths.len() {
                let len = self.lengths[self.length_pos];
                while self.start_pos + len <= index.sequence_keys.len() {
                    if stop_scan() {
                        return None;
                    }
                    let (left_value, right_value) = pair;
                    let sequence_window =
                        &index.sequence_keys[self.start_pos..self.start_pos + len];
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window.iter().flat_map(|&key| {
                            [
                                (key, left_value, Some(right_value)),
                                (key, right_value, Some(left_value)),
                            ]
                        }),
                        stop_scan,
                    )?;
                    self.start_pos += 1;
                    if edits.len() < 2
                        || !state.assignment_feasible_after_edits(group, solution, &edits)
                    {
                        continue;
                    }
                    let scalar_edits = edits
                        .iter()
                        .map(|(entity_index, value)| group.edit(*entity_index, *value))
                        .collect::<Vec<_>>();
                    if let Some(mov) = move_from_edits(
                        group,
                        solution,
                        &scalar_edits,
                        "scalar_assignment_value_long_window_swap",
                    ) {
                        return Some(mov);
                    }
                }
                self.length_pos += 1;
                self.start_pos = 0;
            }
            self.pairs.advance();
            self.length_pos = 0;
            self.start_pos = 0;
        }
        None
    }
}

impl ValueWindowCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let mut pairs = ValuePairCoordinates::new(&index.values, ValuePairKind::Unordered, options);
        if let Some(target) = index.target {
            pairs.start_at_target(&index.values, target);
        }

        let max_len = options
            .max_depth
            .max(3)
            .min(index.sequence_keys.len())
            .max(2);
        Self {
            pairs,
            start_pos: 0,
            len: 2,
            max_len,
        }
    }

    pub(super) fn next<S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
        if index.sequence_keys.len() < 2 {
            return None;
        }
        while let Some(pair) = self.pairs.current(&index.values) {
            while self.start_pos < index.sequence_keys.len() {
                while self.len <= self.max_len {
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    if stop_scan() {
                        return None;
                    }
                    let (left_value, right_value) = pair;
                    let sequence_window =
                        &index.sequence_keys[self.start_pos..self.start_pos + self.len];
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window.iter().flat_map(|&key| {
                            [
                                (key, left_value, Some(right_value)),
                                (key, right_value, Some(left_value)),
                            ]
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
                    if let Some(mov) = move_from_edits(
                        group,
                        solution,
                        &scalar_edits,
                        "scalar_assignment_value_window_swap",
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

impl ValueBlockReassignmentCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let mut pairs = ValuePairCoordinates::new(&index.values, ValuePairKind::Directed, options);
        if let Some(target) = index.target {
            pairs.start_at_target(&index.values, target);
        }

        let max_len = options
            .max_depth
            .max(2)
            .min(index.sequence_keys.len())
            .max(2);
        Self {
            options,
            pairs,
            start_pos: 0,
            len: 2,
            max_len,
        }
    }

    pub(super) fn next<S>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<S>>
    where
        S: PlanningSolution,
    {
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
    let mut edits = Vec::new();
    let mut scanned = 0;
    let mut advance = || {
        scanned += 1;
        super::assignment_candidate::check_chunk(scanned, stop)
    };
    for (key, from, to) in steps {
        let rows = state.sequence_rows(from, key).unwrap_or_default();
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
