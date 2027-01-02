use super::assignment_block::exchange_buckets;
use super::assignment_candidate::{check_chunk, ScalarAssignmentMoveOptions};
use super::assignment_state::ScalarAssignmentState;
use super::assignment_stream::Discovery;
use super::assignment_value_coordinates::{ValuePairCoordinates, ValuePairKind};
use super::assignment_value_index::AssignedValueSequenceIndex;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};
use solverforge_core::domain::PlanningSolution;

#[cfg(test)]
mod tests;

enum Probe {
    Both,
    BothThenRight,
    Right,
    Ordinary,
}

pub(super) struct IntervalCursor {
    pairs: ValuePairCoordinates,
    start: usize,
    key_origin: usize,
    options: ScalarAssignmentMoveOptions,
    probe: Probe,
    promoted: Option<(usize, usize)>, // canonical start offset and span in keys
    #[cfg(test)]
    edits_built: usize,
}

impl IntervalCursor {
    pub(super) fn new(
        options: ScalarAssignmentMoveOptions,
        index: &AssignedValueSequenceIndex,
        rank: usize,
    ) -> Self {
        // Rotate the pair each open and stagger the start by one after each
        // complete pair cycle. Both starts use canonical, unrotated axes.
        let n = index.values.len();
        let count = (n as u128 * n.saturating_sub(1) as u128 / 2).max(1);
        let day = (rank as u128 % count) + (rank as u128 / count);
        let days = index.sequence_keys.len().max(1);
        let pairs = ValuePairCoordinates::new(
            n,
            ValuePairKind::Unordered,
            ScalarAssignmentMoveOptions {
                entity_offset: rank,
                ..options
            },
        );
        Self {
            pairs,
            start: 0,
            key_origin: (day % days as u128) as usize,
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
            #[cfg(test)]
            edits_built: 0,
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
        stop: &mut impl Discovery,
    ) -> Option<(usize, usize)> {
        let side = |key| match (state.sequence_rows(a, key), state.sequence_rows(b, key)) {
            (Some(_), None) => 1,
            (None, Some(_)) => -1,
            _ => 0,
        };
        for i in 0..keys.len().min(8) {
            if stop.poll() {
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
        stop: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>> {
        let mut edits: Vec<CompoundScalarEdit<'a, S>> = Vec::new();
        let keys = index.sequence_keys.canonical();
        while let Some((a, b)) = self.pairs.current(index.values.canonical()) {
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
                    if stop.poll() {
                        return None;
                    }
                    if key < first || key - first >= self.options.max_rematch_size {
                        break;
                    }
                    let width = key - first + 1;
                    let promoted = self.promoted == Some((offset, width));
                    // A promoted end at the span limit cannot feed a longer
                    // prefix. Keep the row checks and their charges, not the edits.
                    let terminal = promoted && width == self.options.max_rematch_size;
                    let mark = edits.len();
                    let mut scanned = mark;
                    for (rows, to) in exchange_buckets(state, key, (a, b)) {
                        for &row in rows {
                            scanned += 1;
                            check_chunk(scanned, stop)?;
                            // A pinned or unsupported row cannot be repaired by
                            // a longer interval. Never emit a partial bucket.
                            if (S::HAS_PINNED_ENTITIES
                                && solution.is_entity_pinned(group.target.descriptor_index, row))
                                || !stop.probes().legal(group, solution, row, Some(to))
                            {
                                break 'points;
                            }
                            if !terminal {
                                edits.push(group.target().compound_edit(row, Some(to)));
                                #[cfg(test)]
                                {
                                    self.edits_built += 1;
                                }
                            }
                        }
                    }
                    if promoted {
                        continue;
                    }
                    if edits.is_empty() {
                        break;
                    }
                    // A later bucket can repair capacity or a boundary edge.
                    // Only complete, feasible prefixes become score points.
                    if probing && width < span {
                        continue;
                    }
                    if mark != edits.len() {
                        // A single key can fill an entire scan chunk. Honor a stop
                        // from its last row before revisiting the full prefix.
                        if edits.len() >= crate::phase::control::GENERATION_POLL_INTERVAL
                            && stop.poll()
                        {
                            return None;
                        }
                        if state.window_feasible(group, solution, &edits, stop)? {
                            ends.push(edits.len());
                        } else if probing && state.guide_penalties {
                            // A stopped path is not a failed probe: retry this same cut.
                            repaired = super::assignment_path::repair_window(
                                group,
                                solution,
                                state,
                                self.options,
                                &mut edits,
                                stop,
                            )?;
                            if repaired {
                                ends.push(edits.len());
                            }
                        }
                    }
                    if probing {
                        break;
                    }
                }
                if stop.poll() {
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
                edits.truncate(last);
                self.probe = Probe::Ordinary;
                if probing {
                    // A repair is distinct from the ordinary swap at this cut.
                    if !repaired {
                        self.promoted = Some((offset, span));
                    }
                } else {
                    self.start += 1;
                }
                return Some(CompoundScalarMove::interval_trial(
                    "scalar_assignment_value_long_window_swap",
                    edits,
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
