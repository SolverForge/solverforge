use super::assignment_block::window_edits;
use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_index::AssignedValueSequenceIndex;
use super::move_build::move_from_coordinates;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;

pub(super) struct ValueRunReleaseCursor {
    value_pos: usize,
    start_pos: usize,
    len: usize,
    max_len: usize,
}

impl ValueRunReleaseCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let max_len = options
            .max_rematch_size
            .min(index.sequence_keys.len())
            .max(options.max_depth.max(2));
        Self {
            value_pos: 0,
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
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.value_pos < index.values.len() {
            while self.start_pos < index.sequence_keys.len() {
                while self.len <= self.max_len {
                    if stop_scan.poll() {
                        return None;
                    }
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    let value = index.values[self.value_pos];
                    let sequence_window = index.sequence_keys.window(self.start_pos, self.len);
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window.map(|key| (key, value, None)),
                        stop_scan,
                    )?;
                    self.len += 1;
                    if edits.len() < 2 {
                        continue;
                    }
                    if let Some(mov) = move_from_coordinates(
                        group,
                        solution,
                        state,
                        &edits,
                        "scalar_assignment_value_run_release",
                        &mut stop_scan.probes(),
                    ) {
                        return Some(mov);
                    }
                }
                self.start_pos += 1;
                self.len = 2;
            }
            self.value_pos += 1;
            self.start_pos = 0;
            self.len = 2;
        }
        None
    }
}
