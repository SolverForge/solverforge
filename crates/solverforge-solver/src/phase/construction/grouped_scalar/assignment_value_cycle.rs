use super::assignment_block::window_edits;
use crate::planning::ScalarEdit;
use smallvec::SmallVec;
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
    rematch_limit: usize,
    resume_full: bool,
}

impl ValueWindowCycleCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let triples = ValueCycleCoordinates::new(index.values.len(), options);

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
            rematch_limit: options.max_rematch_size,
            resume_full: false,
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
        while let Some((first, second, third)) = self.triples.current(&index.values) {
            while self.start_pos < index.sequence_keys.len() {
                while self.len <= self.max_len {
                    if stop_scan() {
                        return None;
                    }
                    if self.start_pos + self.len > index.sequence_keys.len() {
                        break;
                    }
                    let sequence_window = || index.sequence_keys.window(self.start_pos, self.len);
                    if state.guide_penalties && !self.resume_full && self.rematch_limit >= 4 {
                        if let Some(candidate) = self.occupied_cycle(
                            [first, second, third],
                            sequence_window(),
                            group,
                            solution,
                            state,
                            stop_scan,
                        )? {
                            self.resume_full = true;
                            return Some(candidate);
                        }
                    }
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        sequence_window().flat_map(|key| {
                            [
                                (key, first, Some(second)),
                                (key, second, Some(third)),
                                (key, third, Some(first)),
                            ]
                        }),
                        stop_scan,
                    )?;
                    self.resume_full = false;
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

    // Rotate only the values present at each key. A missing participant turns
    // a three-way rotation into a swap; a lone assignment stays in place.
    // The outer Option distinguishes interruption from an ineligible window.
    fn occupied_cycle<'a, S: PlanningSolution>(
        &self,
        values: [usize; 3],
        keys: impl ExactSizeIterator<Item = usize>,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Option<CompoundScalarMove<'a, S>>> {
        let mut edits = SmallVec::<[ScalarEdit<S>; 8]>::new();
        let mut participants = 0u8;
        let mut has_swap = false;
        let mut has_triple = false;
        let len = keys.len();
        let mut first = None;
        for (pos, key) in keys.enumerate() {
            super::assignment_candidate::check_chunk(pos + 1, stop)?;
            if first.get_or_insert(key).checked_add(pos) != Some(key) {
                return Some(None);
            }
            let rows = values.map(|v| state.sequence_members(v, key));
            if rows.iter().any(|bucket| bucket.len() > 1) {
                return Some(None);
            }
            let count = rows.iter().filter(|bucket| !bucket.is_empty()).count();
            if count < 2 {
                if pos == 0 || pos + 1 == len {
                    return Some(None);
                }
                continue;
            }
            if edits.len() + count > self.rematch_limit {
                return Some(None);
            }
            has_swap |= count == 2;
            has_triple |= count == 3;
            for (i, bucket) in rows.iter().enumerate() {
                let Some(&row) = bucket.first() else { continue };
                if S::HAS_PINNED_ENTITIES
                    && solution.is_entity_pinned(group.target.descriptor_index, row)
                {
                    return Some(None);
                }
                let next = (i + 1) % 3;
                let to = values[if rows[next].is_empty() {
                    (i + 2) % 3
                } else {
                    next
                }];
                participants |= 1 << i;
                edits.push(group.edit(row, Some(to)));
            }
        }
        // Pure triples and single-pair windows are already emitted. When all
        // rotations are swaps, both orientations produce the same assignment.
        if !has_swap
            || participants != 0b111
            || (!has_triple && values[1] > values[2])
            || !state.scalar_edits_feasible(group, solution, &edits)
            || edits.iter().any(|edit| {
                let row = edit.entity_index();
                edit.to_value()
                    .and_then(|v| group.sequence_key(solution, row, v))
                    != state.recorded_sequence_key(row)
            })
        {
            return Some(None);
        }
        Some(move_from_edits(
            group,
            solution,
            &edits,
            "scalar_assignment_value_window_cycle",
        ))
    }
}
