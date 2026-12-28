use super::assignment_block::window_edits;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_path::move_from_edits;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::ValueCycleCoordinates;
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;

pub(super) struct ValueWindowCycleCursor {
    triples: ValueCycleCoordinates,
    start_pos: usize,
    len: usize,
    max_len: usize,
}

impl ValueWindowCycleCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let triples = ValueCycleCoordinates::new(&index.values, options);

        let max_len = options
            .max_depth
            .max(2)
            .min(index.sequence_keys.len())
            .max(2);
        Self {
            triples,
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
        while let Some((first, second, third)) = self.triples.current(&index.values) {
            while self.start_pos < index.sequence_keys.len() {
                while self.len <= self.max_len {
                    if stop_scan() {
                        return None;
                    }
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    let sequence_window =
                        &index.sequence_keys[self.start_pos..self.start_pos + self.len];
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window.iter().flat_map(|&key| {
                            [
                                (key, first, Some(second)),
                                (key, second, Some(third)),
                                (key, third, Some(first)),
                            ]
                        }),
                        stop_scan,
                    )?;
                    self.len += 1;
                    if edits.len() < 3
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
                        "scalar_assignment_value_window_cycle",
                    ) {
                        return Some(mov);
                    }
                }
                self.start_pos += 1;
                self.len = 2;
            }
            self.triples.advance();
            self.start_pos = 0;
            self.len = 2;
        }
        None
    }
}
