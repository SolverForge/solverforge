use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_path::move_from_edits;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;

pub(super) struct ValueRunGapSwapCursor {
    pairs: ValuePairCoordinates,
    fill_pos: usize,
    release_pos: usize,
    fill_sequences: Vec<usize>,
    release_sequences: Vec<usize>,
}

#[derive(Clone, Copy)]
struct RunGapWindow {
    target_value: usize,
    source_value: usize,
    fill_sequence: usize,
    release_sequence: usize,
}

#[derive(Clone, Copy)]
struct ValueStep {
    from_value: usize,
    to_value: usize,
    sequence: usize,
}

impl ValueRunGapSwapCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let mut pairs = ValuePairCoordinates::new(&index.values, ValuePairKind::Directed, options);
        if let Some(target) = index.target {
            pairs.start_at_target(&index.values, target);
        }

        Self {
            pairs,
            fill_pos: 0,
            release_pos: 0,
            fill_sequences: Vec::new(),
            release_sequences: Vec::new(),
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
        while let Some((target_value, source_value)) = self.pairs.current(&index.values) {
            self.ensure_pair_loaded(index, state, stop_scan)?;
            while self.fill_pos < self.fill_sequences.len() {
                // The two flanks stop being islands as soon as the gap is filled.
                // Prefer a surviving island without dropping either flank.
                if self.release_pos == 0 && index.target == Some(target_value) {
                    let fill = self.fill_sequences[self.fill_pos];
                    if let Some(first) = self
                        .release_sequences
                        .iter()
                        .position(|&key| key.abs_diff(fill) > 1)
                    {
                        self.release_sequences[..=first].rotate_right(1);
                    }
                }
                while self.release_pos < self.release_sequences.len() {
                    if stop_scan() {
                        return None;
                    }
                    let fill_sequence = self.fill_sequences[self.fill_pos];
                    let release_sequence = self.release_sequences[self.release_pos];
                    self.release_pos += 1;
                    let edits = self.swap_edits(
                        group,
                        solution,
                        state,
                        RunGapWindow {
                            target_value,
                            source_value,
                            fill_sequence,
                            release_sequence,
                        },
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
                        "scalar_assignment_value_run_gap_swap",
                    ) {
                        return Some(mov);
                    }
                }
                self.fill_pos += 1;
                self.release_pos = 0;
            }
            self.advance_pair();
        }
        None
    }

    fn ensure_pair_loaded(
        &mut self,
        index: &AssignedValueSequenceIndex,
        state: &ScalarAssignmentState,
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        if !self.fill_sequences.is_empty() || !self.release_sequences.is_empty() {
            return Some(());
        }
        let (target, source) = self.pairs.current(&index.values)?;
        for &key in &index.sequence_keys {
            if stop_scan() {
                self.fill_sequences.clear();
                self.release_sequences.clear();
                return None;
            }
            if state.has_value(source, key) {
                if is_single_gap(state, target, key) {
                    self.fill_sequences.push(key);
                }
            } else if state.has_value(target, key) {
                self.release_sequences.push(key);
            }
        }
        self.release_sequences
            .sort_by_key(|&key| (!is_single_island(state, target, key), key));
        Some(())
    }

    fn advance_pair(&mut self) {
        self.pairs.advance();
        self.fill_pos = 0;
        self.release_pos = 0;
        self.fill_sequences.clear();
        self.release_sequences.clear();
    }

    fn swap_edits<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        window: RunGapWindow,
    ) -> Vec<(usize, Option<usize>)>
    where
        S: PlanningSolution,
    {
        let mut edits = Vec::new();
        push_reassign_edits(
            group,
            solution,
            state,
            ValueStep {
                from_value: window.source_value,
                to_value: window.target_value,
                sequence: window.fill_sequence,
            },
            &mut edits,
        );
        push_reassign_edits(
            group,
            solution,
            state,
            ValueStep {
                from_value: window.target_value,
                to_value: window.source_value,
                sequence: window.release_sequence,
            },
            &mut edits,
        );
        edits
    }
}

fn push_reassign_edits<S>(
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &ScalarAssignmentState,
    step: ValueStep,
    edits: &mut Vec<(usize, Option<usize>)>,
) where
    S: PlanningSolution,
{
    let Some(entities) = state.sequence_rows(step.from_value, step.sequence) else {
        return;
    };
    for entity_index in entities {
        if state.current_value(*entity_index) != Some(step.to_value)
            && group.value_is_legal(solution, *entity_index, Some(step.to_value))
        {
            edits.push((*entity_index, Some(step.to_value)));
        }
    }
}

fn is_single_gap(state: &ScalarAssignmentState, value: usize, sequence: usize) -> bool {
    !state.has_value(value, sequence)
        && sequence
            .checked_sub(1)
            .is_some_and(|previous| state.has_value(value, previous))
        && sequence
            .checked_add(1)
            .is_some_and(|next| state.has_value(value, next))
}

impl ScalarAssignmentState {
    fn has_value(&self, value: usize, sequence: usize) -> bool {
        self.sequence_rows(value, sequence).is_some()
    }
}

fn is_single_island(state: &ScalarAssignmentState, value: usize, sequence: usize) -> bool {
    state.has_value(value, sequence)
        && sequence
            .checked_sub(1)
            .is_none_or(|previous| !state.has_value(value, previous))
        && sequence
            .checked_add(1)
            .is_none_or(|next| !state.has_value(value, next))
}
