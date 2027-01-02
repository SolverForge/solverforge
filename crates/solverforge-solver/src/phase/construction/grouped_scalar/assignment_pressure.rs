use super::{adjacent_sequences, ScalarAssignmentBinding, ScalarAssignmentState};

use std::cmp::Reverse;

#[cfg(test)]
#[path = "tests/assigned_pressure.rs"]
mod tests;

#[cfg(test)]
#[path = "assignment_pressure/tests.rs"]
mod pool_tests;

pub(super) type PressureKey = (Reverse<usize>, Reverse<usize>, Option<i64>, usize);

pub(super) type TargetKey = (usize, usize, usize, usize, usize);

// Optional orders can be much shorter than reassignment. Keep the larger
// buffer available even when the families reopen in a different order.
fn take_pressure_rows(pool: &mut Vec<Vec<usize>>, len: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let best = pool
        .iter()
        .enumerate()
        .filter(|(_, rows)| rows.capacity() >= len)
        .min_by_key(|(_, rows)| rows.capacity())
        .map(|(index, _)| index);
    match best {
        Some(index) => pool.swap_remove(index),
        None => pool.pop().unwrap_or_default(),
    }
}

impl ScalarAssignmentState {
    pub(in super::super) fn assigned_by_pressure<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        optional_only: bool,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Vec<usize>> {
        // Recompute against the live solution on every open. Only storage survives.
        self.pressure_keys.clear();
        for row in 0..self.rows.len() {
            super::super::assignment_candidate::check_chunk(row, &mut || stop() || work.stopped())?;
            let Some(value) = self.rows[row].value() else {
                continue;
            };
            if optional_only && self.is_required(row) {
                continue;
            }
            if let Some(cost) = work.meter() {
                cost.pressure_keys += 1;
            }
            let len = self.sequence_run_len(row, value, work, stop)?;
            self.pressure_keys.push((
                Reverse(len),
                Reverse(self.assigned_count(value)),
                group.entity_order_key(solution, row),
                row,
            ));
        }
        if stop() || work.stopped() {
            return None;
        }
        // The row index breaks every tie, so no stable-sort buffer is needed.
        let large = self.pressure_keys.len() > crate::phase::control::GENERATION_POLL_INTERVAL;
        let mut comparisons = 0;
        let sorted = crate::phase::control::sort_observed(
            &mut self.pressure_keys,
            |a, b| {
                comparisons += 1;
                a.cmp(b)
            },
            || stop() || work.stopped(),
        );
        if let Some(cost) = work.meter() {
            cost.comparisons += comparisons;
        }
        sorted?;
        // Release, transfer and reassignment can be live together. Each
        // borrows one buffer until exhaustion or the end of the step.
        let mut rows = take_pressure_rows(&mut self.pressure_rows, self.pressure_keys.len());
        if large {
            rows.reserve(self.pressure_keys.len());
            for chunk in self
                .pressure_keys
                .chunks(crate::phase::control::GENERATION_POLL_INTERVAL)
            {
                if stop() || work.stopped() {
                    self.recycle_pressure(rows);
                    return None;
                }
                rows.extend(chunk.iter().map(|key| key.3));
            }
            self.pressure_keys.clear();
        } else {
            rows.extend(self.pressure_keys.drain(..).map(|key| key.3));
        }
        Some(rows)
    }

    pub(in super::super) fn recycle_pressure(&mut self, mut rows: Vec<usize>) {
        if rows.capacity() != 0 {
            rows.clear();
            self.pressure_rows.push(rows);
        }
    }

    pub(in super::super) fn sort_values_by_target_pressure<S>(
        &mut self,
        support: &solverforge_core::fast_hash::FastMap<usize, usize>,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        values: &mut Vec<usize>,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        if values.len() < 2 {
            return Some(());
        }
        // Evaluate each binding key once. The original slot preserves priority
        // ties, including repeated values. Never resume a half-ranked row.
        let key = |state: &Self, index, value| {
            (
                state.target_sequence_pressure(group, solution, entity_index, value),
                support.get(&value).copied().unwrap_or(usize::MAX),
                state.assigned_count(value),
                index,
                value,
            )
        };
        self.target_keys.clear();
        if values.len() > crate::phase::control::GENERATION_POLL_INTERVAL {
            // Reuse the empty allocation. Extract the largest key into the
            // last slot first so no final reverse or second buffer is needed.
            let mut heap =
                std::collections::BinaryHeap::from(std::mem::take(&mut self.target_keys));
            let result = (|| {
                for (index, &value) in values.iter().enumerate() {
                    super::super::assignment_candidate::check_chunk(index, stop)?;
                    heap.push(key(self, index, value));
                }
                for (index, slot) in values.iter_mut().rev().enumerate() {
                    super::super::assignment_candidate::check_chunk(index, stop)?;
                    *slot = heap.pop().expect("one key per candidate").4;
                }
                Some(())
            })();
            self.target_keys = heap.into_vec();
            if result.is_none() {
                values.clear();
            }
            return result;
        }
        self.target_keys.reserve(values.len());
        for (index, value) in values.drain(..).enumerate() {
            super::super::assignment_candidate::check_chunk(index, stop)?;
            self.target_keys.push(key(self, index, value));
        }
        if stop() {
            return None;
        }
        self.target_keys.sort_unstable();
        values.extend(self.target_keys.drain(..).map(|key| key.4));
        Some(())
    }

    // A materialized run covers every member of every occupied coordinate.
    // Zero denotes an unpriced coordinate. Invalidate before splitting or joining.
    pub(super) fn invalidate_run(&mut self, value: usize, sequence: usize) {
        if self.run_lengths.is_empty() {
            return;
        }
        let clear = |state: &mut Self, key| {
            let Some(rows) = state.assigned_by_sequence.get(&(value, key)) else {
                return false;
            };
            if state.run_lengths[rows[0]] == 0 {
                return false;
            }
            for &row in rows {
                state.run_lengths[row] = 0;
            }
            true
        };
        if clear(self, sequence) {
            for key in (0..sequence).rev() {
                if !clear(self, key) {
                    break;
                }
            }
            for key in sequence..usize::MAX {
                if !clear(self, key + 1) {
                    break;
                }
            }
        }
    }

    fn sequence_run_len(
        &mut self,
        row: usize,
        value: usize,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<usize> {
        let Some(key) = self.rows[row].sequence() else {
            return Some(0);
        };
        if self.run_lengths.is_empty() {
            self.run_lengths.resize(self.rows.len(), 0);
        }
        if self.run_lengths[row] != 0 {
            return Some(self.run_lengths[row]);
        }
        let mut scanned = 0usize;
        let mut occupied = |k| {
            scanned += 1;
            super::super::assignment_candidate::check_chunk(scanned, &mut || {
                stop() || work.stopped()
            })?;
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            Some(self.sequence_has_value(value, k))
        };
        let mut first = key;
        while first > 0 && occupied(first - 1)? {
            first -= 1;
        }
        let mut last = key;
        while last < usize::MAX && occupied(last + 1)? {
            last += 1;
        }
        let len = last - first + 1;
        for k in first..=last {
            if let Some(cost) = work.meter() {
                cost.probes += 1;
            }
            for &member in &self.assigned_by_sequence[&(value, k)] {
                scanned += 1;
                if scanned.is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL)
                    && (stop() || work.stopped())
                {
                    // Invalidation assumes each cached run covers all its members.
                    self.run_lengths.clear();
                    return None;
                }
                self.run_lengths[member] = len;
            }
        }
        Some(len)
    }

    fn target_sequence_pressure<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        value: usize,
    ) -> usize {
        let Some(sequence_key) = group.sequence_key(solution, entity_index, value) else {
            return 1;
        };
        let neighbors = adjacent_sequences(sequence_key)
            .filter(|sequence| self.sequence_has_value(value, *sequence))
            .count();
        // Joining two nominated runs closes a gap. Adding another member at
        // an occupied point does not. Keep ordinary pressure order otherwise.
        if self.guide_penalties
            && self.sequence_target == Some(value)
            && neighbors == 2
            && !self.sequence_has_value(value, sequence_key)
        {
            0
        } else {
            1 + neighbors
        }
    }

    fn sequence_has_value(&self, value: usize, sequence_key: usize) -> bool {
        self.assigned_by_sequence
            .get(&(value, sequence_key))
            .is_some_and(|entities| !entities.is_empty())
    }
}
impl ScalarAssignmentState {
    // The scorer's grouping key is opaque. Only an exact match of the entire
    // source membership AND every declared coordinate identifies a value.
    pub(crate) fn target_sequence(&mut self, members: &mut [solverforge_scoring::SequenceMember]) {
        self.sequence_target = members
            .chunk_by_mut(|a, b| a.group_start == b.group_start)
            .filter_map(|group| {
                let value = self.current_value(group[0].row)?;
                if self.assigned_count(value) != group.len() {
                    return None;
                }
                // Equal cardinality proves full coverage only for distinct source rows.
                group.sort_unstable_by_key(|m| m.row);
                group
                    .iter()
                    .enumerate()
                    .all(|(i, m)| {
                        (i == 0 || group[i - 1].row != m.row)
                            && self.current_value(m.row) == Some(value)
                            && self
                                .recorded_sequence_key(m.row)
                                .is_some_and(|key| usize::try_from(m.point) == Ok(key))
                    })
                    .then_some(value)
            })
            .min();
    }
}
impl ScalarAssignmentState {
    pub(in super::super) fn pressure_order<S: solverforge_core::domain::PlanningSolution>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        optional_only: bool,
        offset: usize,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<Vec<usize>> {
        let mut rows = self.assigned_by_pressure(group, solution, optional_only, work, stop)?;
        let rotated =
            super::super::assignment_candidate::rotate_positions(&mut rows, offset, &mut || {
                stop() || work.stopped()
            });
        if rotated.is_none()
            || self
                .guide_endpoints(group, solution, &mut rows, work, stop)
                .is_none()
        {
            self.recycle_pressure(rows);
            return None;
        }
        Some(rows)
    }

    // Rotate one nominee to the front. History remains in membership, even
    // when it is pinned and cannot itself be nominated.
    fn guide_endpoints<S: solverforge_core::domain::PlanningSolution>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        rows: &mut Vec<usize>,
        work: &mut impl crate::stats::choice::Observe,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        use super::super::assignment_candidate::{check_chunk, rotate_positions};
        if !self.guide_penalties {
            return Some(());
        }
        let large = rows.len() > crate::phase::control::GENERATION_POLL_INTERVAL;
        if S::HAS_PINNED_ENTITIES {
            let mut kept = 0;
            for i in 0..rows.len() {
                if large {
                    check_chunk(i, &mut || stop() || work.stopped())?;
                }
                let row = rows[i];
                if !solution.is_entity_pinned(group.target.descriptor_index, row) {
                    rows[kept] = row;
                    kept += 1;
                }
            }
            rows.truncate(kept);
        }
        for (i, &row) in rows.iter().enumerate() {
            if large {
                check_chunk(i, &mut || stop() || work.stopped())?;
            }
            let (Some(key), Some(value)) = (self.rows[row].sequence(), self.rows[row].value())
            else {
                continue;
            };
            if self.sequence_target.is_some_and(|target| target != value) {
                continue;
            }
            if adjacent_sequences(key).any(|neighbor| {
                if let Some(cost) = work.meter() {
                    cost.probes += 1;
                }
                !self.sequence_has_value(value, neighbor)
            }) || key == 0
                || key == usize::MAX
            {
                return rotate_positions(&mut rows[..=i], i, &mut || stop() || work.stopped());
            }
        }
        Some(())
    }
}
