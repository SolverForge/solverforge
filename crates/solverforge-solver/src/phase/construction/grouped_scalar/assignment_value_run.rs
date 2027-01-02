use super::assignment_block::window_edits;
use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use super::move_build::move_from_window;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::phase::control::sort_observed;

#[cfg(test)]
#[path = "tests/release_order.rs"]
mod release_order;
mod run_exchange;
#[cfg(test)]
mod tests;

pub(super) struct ValueRunGapSwapCursor {
    pairs: ValuePairCoordinates,
    // Longer exchanges, after every single-key exchange of every pair.
    runs: Option<run_exchange::RunExchangeCursor>,
    fill_pos: usize,
    release_pos: usize,
    fill_sequences: Vec<usize>,
    release_sequences: Vec<usize>,
}

impl ValueRunGapSwapCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        Self {
            pairs: directed_pairs(options, index),
            runs: None,
            fill_pos: 0,
            release_pos: 0,
            fill_sequences: Vec::new(),
            release_sequences: Vec::new(),
        }
    }

    /// Opens the family. `run_exchanges` adds exchanges of unequal stretches
    /// after the single-key ones; static searches leave them out, so their
    /// move stream stays the same.
    pub(super) fn open(
        options: ScalarAssignmentMoveOptions,
        run_exchanges: bool,
        index: &AssignedValueSequenceIndex,
    ) -> Self {
        let mut cursor = Self::new(options, index);
        if run_exchanges {
            cursor.runs = Some(run_exchange::RunExchangeCursor::new(options, index));
        }
        cursor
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
                    if stop_scan.poll() {
                        return None;
                    }
                    let fill_sequence = self.fill_sequences[self.fill_pos];
                    let release_sequence = self.release_sequences[self.release_pos];
                    // Static gap swaps historically allow legal subsets. Adaptive
                    // exchanges move both buckets intact, even for one-key runs.
                    let required = self.runs.as_ref().map(|runs| {
                        let rows = state.sequence_members(source_value, fill_sequence).len()
                            + state.sequence_members(target_value, release_sequence).len();
                        (rows, runs.limit)
                    });
                    if required.is_some_and(|(rows, limit)| rows > limit) {
                        self.release_pos += 1;
                        continue;
                    }
                    let edits = window_edits(
                        group,
                        solution,
                        state,
                        [
                            (fill_sequence, source_value, Some(target_value)),
                            (release_sequence, target_value, Some(source_value)),
                        ],
                        stop_scan,
                    )?;
                    self.release_pos += 1;
                    if edits.len() < 2 || required.is_some_and(|(rows, _)| edits.len() != rows) {
                        continue;
                    }
                    if let Some(mov) = move_from_window(
                        group,
                        solution,
                        state,
                        edits,
                        "scalar_assignment_value_run_gap_swap",
                        &mut stop_scan.probes(),
                    ) {
                        return Some(mov);
                    }
                }
                self.fill_pos += 1;
                self.release_pos = 0;
            }
            self.advance_pair();
        }
        self.runs
            .as_mut()?
            .next(index, group, solution, state, stop_scan)
    }

    fn ensure_pair_loaded(
        &mut self,
        index: &AssignedValueSequenceIndex,
        state: &ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<()> {
        if !self.fill_sequences.is_empty() || !self.release_sequences.is_empty() {
            return Some(());
        }
        let (target, source) = self.pairs.current(&index.values)?;
        for &key in index.sequence_keys.iter() {
            if stop_scan.poll() {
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
        let rank = |key| (!is_single_island(state, target, key), key);
        if sort_observed(
            &mut self.release_sequences,
            |&left, &right| rank(left).cmp(&rank(right)),
            || stop_scan.poll(),
        )
        .is_none()
        {
            self.fill_sequences.clear();
            self.release_sequences.clear();
            return None;
        }
        Some(())
    }

    fn advance_pair(&mut self) {
        self.pairs.advance();
        self.fill_pos = 0;
        self.release_pos = 0;
        self.fill_sequences.clear();
        self.release_sequences.clear();
    }
}

/// Whether the pull belongs to a search that learns family shares.
pub(super) fn learning(work: &mut impl crate::stats::choice::Observe) -> bool {
    work.ledger()
        .is_some_and(|w| w.protect_effects && w.learn_family)
}

fn directed_pairs(
    options: ScalarAssignmentMoveOptions,
    index: &AssignedValueSequenceIndex,
) -> ValuePairCoordinates {
    let mut pairs = ValuePairCoordinates::new(index.values.len(), ValuePairKind::Directed, options);
    if let Some(target) = index.target {
        pairs.start_at_target(&index.values, target);
    }
    pairs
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
