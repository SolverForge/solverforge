use super::assignment_block::exchange_buckets;
use super::assignment_candidate::{check_chunk, ScalarAssignmentMoveOptions};
use super::assignment_state::ScalarAssignmentState;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::planning::ScalarEdit;
use solverforge_core::domain::PlanningSolution;

enum Probe {
    Both,
    BothThenRight,
    Right,
    Ordinary,
}

pub(super) struct IntervalCursor {
    pairs: ValuePairCoordinates,
    start: usize,
    value_origin: usize,
    key_origin: usize,
    options: ScalarAssignmentMoveOptions,
    probe: Probe,
    promoted: Option<(usize, usize)>,
}

impl IntervalCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
        rank: usize,
    ) -> Self {
        // Rotate the pair each open and stagger the start by one after each
        // complete pair cycle. The shared axes already carry a step rotation.
        let n = index.values.len();
        let count = (n as u128 * n.saturating_sub(1) as u128 / 2).max(1);
        let day = (rank as u128 % count) + (rank as u128 / count);
        let days = index.sequence_keys.len().max(1);
        let unrotate = |size: usize| size - options.entity_offset % size;
        let pairs = ValuePairCoordinates::new(
            &index.values,
            ValuePairKind::Unordered,
            ScalarAssignmentMoveOptions {
                entity_offset: rank,
                ..options
            },
        );
        Self {
            pairs,
            start: 0,
            value_origin: unrotate(n.max(1)),
            key_origin: (unrotate(days) + (day % days as u128) as usize) % days,
            options,
            // Invert the preference on the next circuit so each start
            // also receives an ordinary opening even on an even horizon.
            probe: match ((rank as u128 / count % days as u128)
                ^ (rank as u128 / count / days as u128))
                & 3
            {
                1 => Probe::BothThenRight,
                3 => Probe::Both,
                _ => Probe::Ordinary,
            },
            promoted: None,
        }
    }

    // A swap preserves the total number of interior occupancy transitions.
    // Opposite exclusive occupants at a cut remove two transitions. Look
    // for a span joining both cuts before allowing a neutral left cut.
    fn joining_span(
        &self,
        keys: &[usize],
        state: &ScalarAssignmentState,
        a: usize,
        b: usize,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<(usize, usize)> {
        let side = |key| match (state.sequence_rows(a, key), state.sequence_rows(b, key)) {
            (Some(_), None) => 1,
            (None, Some(_)) => -1,
            _ => 0,
        };
        for i in 0..keys.len().min(8) {
            if stop() {
                return None;
            }
            let offset = (self.key_origin + i) % keys.len();
            let key = keys[offset];
            let mut last = side(key);
            let left = key.checked_sub(1).map_or(0, side) * last;
            if matches!(self.probe, Probe::Right) {
                if left != 0 || (last == 0 && state.sequence_rows(a, key).is_none()) {
                    continue;
                }
            } else if left != -1 {
                continue;
            }
            for len in 1..=self.options.max_rematch_size.min(8) {
                let Some(next) = key.checked_add(len) else {
                    break;
                };
                let current = side(next);
                if current != 0 && current == -last {
                    return Some((offset, len));
                }
                last = current;
            }
        }
        Some((0, 0))
    }

    fn advance_probe(&mut self) {
        self.probe = match self.probe {
            Probe::BothThenRight => Probe::Right,
            _ => Probe::Ordinary,
        };
    }

    pub(super) fn next<'a, S: PlanningSolution>(
        &mut self,
        index: &AssignedValueSequenceIndex,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        edits: &mut Vec<ScalarEdit<S>>,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>> {
        let keys = &index.sequence_keys;
        while let Some((a, b)) = self.pairs.canonical_pair(&index.values, self.value_origin) {
            while self.start < keys.len() {
                let probing = !matches!(self.probe, Probe::Ordinary);
                let (offset, span) = if probing {
                    let candidate = self.joining_span(keys, state, a, b, stop)?;
                    if candidate.1 == 0 {
                        self.advance_probe();
                        continue;
                    }
                    candidate
                } else {
                    ((self.key_origin + self.start) % keys.len(), 0)
                };
                let first = keys[offset];
                edits.clear();
                let mut ends = Vec::new();
                let mut repaired = false;
                // Rotation changes the order of starts, never adjacency. Empty
                // leading keys duplicate a later start; interior gaps cost span.
                let points = keys[offset..].iter().chain(&keys[..offset]);
                'points: for &key in points {
                    if stop() {
                        return None;
                    }
                    if key < first || key - first >= self.options.max_rematch_size {
                        break;
                    }
                    let mark = edits.len();
                    for (rows, to) in exchange_buckets(state, key, (a, b)) {
                        for &row in rows {
                            check_chunk(edits.len() + 1, stop)?;
                            // A pinned or unsupported row cannot be repaired by
                            // a longer interval. Never emit a partial bucket.
                            if (S::HAS_PINNED_ENTITIES
                                && solution.is_entity_pinned(group.target.descriptor_index, row))
                                || !group.value_is_legal(solution, row, Some(to))
                            {
                                break 'points;
                            }
                            edits.push(group.edit(row, Some(to)));
                        }
                    }
                    if edits.is_empty() {
                        break;
                    }
                    // A later bucket can repair capacity or a boundary edge.
                    // Only complete, feasible prefixes become score points.
                    if probing && key - first + 1 < span {
                        continue;
                    }
                    if mark != edits.len() && self.promoted != Some((offset, edits.len())) {
                        if state.scalar_edits_feasible(group, solution, edits) {
                            ends.push(edits.len());
                        } else if probing && state.guide_penalties {
                            // A stopped path is not a failed probe: retry this same cut.
                            let mut cancelled = false;
                            repaired = super::assignment_path::repair_window(
                                group,
                                solution,
                                state,
                                self.options,
                                edits,
                                &mut || {
                                    cancelled = cancelled || stop();
                                    cancelled
                                },
                            );
                            if cancelled {
                                return None;
                            }
                            if repaired {
                                ends.push(edits.len());
                            }
                        }
                    }
                    if probing {
                        break;
                    }
                }
                if stop() {
                    return None;
                }
                let Some(&last) = ends.last() else {
                    if probing {
                        self.advance_probe();
                    } else {
                        self.start += 1;
                    }
                    continue;
                };
                let mut flat = Vec::with_capacity(last);
                for edit in &edits[..last] {
                    check_chunk(flat.len(), stop)?;
                    flat.push(
                        group
                            .target()
                            .compound_edit(edit.entity_index(), edit.to_value()),
                    );
                }
                self.probe = Probe::Ordinary;
                if probing {
                    // A repair's edit count names no ordinary prefix.
                    if !repaired {
                        self.promoted = Some((offset, last));
                    }
                } else {
                    self.start += 1;
                }
                return Some(CompoundScalarMove::interval_trial(
                    "scalar_assignment_value_long_window_swap",
                    flat,
                    ends,
                ));
            }
            self.promoted = None;
            self.pairs.advance();
            self.start = 0;
        }
        None
    }
}
