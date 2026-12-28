use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_path::move_from_edits;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use solverforge_core::fast_hash::FastSet;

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
                    self.start_pos += 1;
                    let edits = value_window_edits(
                        group,
                        solution,
                        state,
                        left_value,
                        right_value,
                        sequence_window,
                    );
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
                    self.len += 1;
                    let edits = value_window_edits(
                        group,
                        solution,
                        state,
                        left_value,
                        right_value,
                        sequence_window,
                    );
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
                    self.len += 1;
                    let edits = self.window_edits(
                        group,
                        solution,
                        state,
                        source_value,
                        target_value,
                        sequence_window,
                    );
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

    #[allow(clippy::too_many_arguments)]
    fn window_edits<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        source_value: usize,
        target_value: usize,
        sequence_window: &[usize],
    ) -> Vec<(usize, Option<usize>)>
    where
        S: PlanningSolution,
    {
        let mut edits = Vec::new();
        for sequence_key in sequence_window {
            if let Some(source_entities) = state.sequence_rows(source_value, *sequence_key) {
                for entity_index in source_entities {
                    if state.current_value(*entity_index) != Some(target_value)
                        && group.value_is_legal(solution, *entity_index, Some(target_value))
                    {
                        edits.push((*entity_index, Some(target_value)));
                    }
                }
            }
        }
        edits
    }
}

#[allow(clippy::too_many_arguments)]
fn value_window_edits<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    left_value: usize,
    right_value: usize,
    sequence_window: &[usize],
) -> Vec<(usize, Option<usize>)>
where
    S: PlanningSolution,
{
    let mut edits = Vec::new();
    let mut touched = FastSet::default();
    for sequence_key in sequence_window {
        if let Some(left_entities) = state.sequence_rows(left_value, *sequence_key) {
            for entity_index in left_entities {
                if touched.insert(*entity_index)
                    && state.current_value(*entity_index) != Some(right_value)
                    && group.value_is_legal(solution, *entity_index, Some(right_value))
                {
                    edits.push((*entity_index, Some(right_value)));
                }
            }
        }
        if let Some(right_entities) = state.sequence_rows(right_value, *sequence_key) {
            for entity_index in right_entities {
                if touched.insert(*entity_index)
                    && state.current_value(*entity_index) != Some(left_value)
                    && group.value_is_legal(solution, *entity_index, Some(left_value))
                {
                    edits.push((*entity_index, Some(left_value)));
                }
            }
        }
    }
    edits
}
