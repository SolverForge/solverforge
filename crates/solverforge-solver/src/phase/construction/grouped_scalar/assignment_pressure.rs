use super::{adjacent_sequences, ScalarAssignmentBinding, ScalarAssignmentState};

use std::cmp::Reverse;

pub(super) type PressureKey = (Reverse<usize>, Reverse<usize>, Option<i64>, usize);

impl ScalarAssignmentState {
    pub(in super::super) fn assigned_by_pressure<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        optional_only: bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Vec<usize> {
        // Recompute against the live solution on every open. Only storage survives.
        self.pressure_keys.clear();
        for (row, &value) in self.values.iter().enumerate() {
            let Some(value) = value else { continue };
            if optional_only && self.is_required(row) {
                continue;
            }
            if let Some(w) = work.ledger() {
                w.meter.pressure_keys += 1;
            }
            self.pressure_keys.push((
                Reverse(self.sequence_run_len(group, solution, row, value, work)),
                Reverse(self.assigned_count(value)),
                group.entity_order_key(solution, row),
                row,
            ));
        }
        // The row index breaks every tie, so no stable-sort buffer is needed.
        self.pressure_keys.sort_unstable_by(|a, b| {
            if let Some(w) = work.ledger() {
                w.meter.comparisons += 1;
            }
            a.cmp(b)
        });
        self.pressure_keys.drain(..).map(|key| key.3).collect()
    }

    pub(in super::super) fn sort_values_by_target_pressure<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        values: &mut [usize],
    ) {
        values.sort_by_key(|value| {
            (
                self.target_sequence_neighbor_count(group, solution, entity_index, *value),
                self.assigned_count(*value),
                group.value_order_key(solution, entity_index, *value),
                *value,
            )
        });
    }

    fn sequence_run_len<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        value: usize,
        work: &mut impl crate::stats::choice::Observe,
    ) -> usize {
        let Some(sequence_key) = group.sequence_key(solution, entity_index, value) else {
            return 0;
        };
        let mut len = 1;
        let mut previous = sequence_key;
        while let Some(next) = previous.checked_sub(1) {
            if let Some(w) = work.ledger() {
                w.meter.probes += 1;
            }
            if !self.sequence_has_value(value, next) {
                break;
            }
            len += 1;
            previous = next;
        }
        let mut next = sequence_key;
        while let Some(sequence) = next.checked_add(1) {
            if let Some(w) = work.ledger() {
                w.meter.probes += 1;
            }
            if !self.sequence_has_value(value, sequence) {
                break;
            }
            len += 1;
            next = sequence;
        }
        len
    }

    fn target_sequence_neighbor_count<S>(
        &self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity_index: usize,
        value: usize,
    ) -> usize {
        let Some(sequence_key) = group.sequence_key(solution, entity_index, value) else {
            return 0;
        };
        adjacent_sequences(sequence_key)
            .filter(|sequence| self.sequence_has_value(value, *sequence))
            .count()
    }

    fn sequence_has_value(&self, value: usize, sequence_key: usize) -> bool {
        self.assigned_by_sequence
            .get(&(value, sequence_key))
            .is_some_and(|entities| !entities.is_empty())
    }
}
