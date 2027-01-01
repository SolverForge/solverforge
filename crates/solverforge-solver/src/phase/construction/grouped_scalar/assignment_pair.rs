use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{check_chunk, ScalarAssignmentMoveOptions};
use super::assignment_cycle::RematchPass;
use super::assignment_state::ScalarAssignmentState;
use super::move_build::move_from_coordinates;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use crate::phase::control::sort_observed;
use solverforge_core::fast_hash::FastMap;

#[cfg(test)]
#[path = "tests/pair_order.rs"]
mod tests;

// Rotate only local buffers. Count swaps across buckets so a run of short
// rematch groups observes the same bound as one long sequence window.
fn rotate_seeded<T>(
    rows: &mut [T],
    offset: usize,
    swaps: &mut usize,
    stop: &mut impl FnMut() -> bool,
) -> Option<()> {
    let split = offset % rows.len().max(1);
    if split == 0 {
        return Some(());
    }
    let mut reverse = |part: &mut [T]| {
        for i in 0..part.len() / 2 {
            check_chunk(*swaps, stop)?;
            part.swap(i, part.len() - 1 - i);
            *swaps += 1;
        }
        Some(())
    };
    let (left, right) = rows.split_at_mut(split);
    reverse(left)?;
    reverse(right)?;
    reverse(rows)
}

enum PairWindowKind {
    SequenceWindow,
    Swap,
    Rematch,
    PairedReassignment,
}

pub(super) struct PairWindowCursor {
    kind: PairWindowKind,
    assigned: Vec<(i64, Option<usize>, usize, usize)>,
    groups: Vec<Vec<usize>>,
    group_pos: usize,
    pass: RematchPass,
    left_pos: usize,
    right_pos: usize,
    left_values: Vec<usize>,
    right_values: Vec<usize>,
    left_value_pos: usize,
    right_value_pos: usize,
    options: ScalarAssignmentMoveOptions,
}

impl PairWindowCursor {
    pub(super) fn sequence_window<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let mut assigned = Vec::new();
        if group.has_position_metadata() && group.has_sequence_metadata() {
            for entity_index in 0..group.entity_count(solution) {
                check_chunk(entity_index, should_stop)?;
                let Some(value) = state.current_value(entity_index) else {
                    continue;
                };
                let Some(position_key) = group.position_key(solution, entity_index) else {
                    continue;
                };
                assigned.push((
                    position_key,
                    state.recorded_sequence_key(entity_index),
                    entity_index,
                    value,
                ));
            }
            if should_stop() {
                return None;
            }
            sort_observed(&mut assigned, Ord::cmp, &mut *should_stop)?;
            rotate_seeded(&mut assigned, options.entity_offset, &mut 0, should_stop)?;
        }
        Some(Self::from_assigned(
            PairWindowKind::SequenceWindow,
            assigned,
            options,
        ))
    }

    pub(super) fn swap<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        state.position_order(group, solution, options, should_stop)?;
        Some(Self::from_assigned(
            PairWindowKind::Swap,
            Vec::new(),
            options,
        ))
    }

    pub(super) fn rematch<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        state.position_order(group, solution, options, should_stop)?;
        let mut by_sequence: FastMap<Option<usize>, Vec<usize>> = FastMap::default();
        let mut sequence_keys = Vec::new();
        // Filter the canonical order before rotating each bucket independently.
        let rows = state.position_rows();
        let split = rows.len() - options.entity_offset % rows.len().max(1);
        for (i, &entity_index) in rows[split..].iter().chain(&rows[..split]).enumerate() {
            check_chunk(i, should_stop)?;
            let key = state.recorded_sequence_key(entity_index);
            let bucket = by_sequence.entry(key).or_default();
            if bucket.is_empty() {
                sequence_keys.push(key);
            }
            bucket.push(entity_index);
        }
        if should_stop() {
            return None;
        }
        sort_observed(&mut sequence_keys, Ord::cmp, &mut *should_stop)?;
        let mut swaps = 0;
        let split = options.entity_offset % sequence_keys.len().max(1);
        let (head, tail) = sequence_keys.split_at(split);
        let mut groups = Vec::with_capacity(sequence_keys.len());
        for (i, sequence_key) in tail.iter().chain(head).enumerate() {
            check_chunk(i, should_stop)?;
            let mut bucket = by_sequence.remove(sequence_key)?;
            rotate_seeded(&mut bucket, options.entity_offset, &mut swaps, should_stop)?;
            groups.push(bucket);
        }
        Some(Self {
            groups,
            pass: RematchPass::new(state, group),
            ..Self::from_assigned(PairWindowKind::Rematch, Vec::new(), options)
        })
    }

    pub(super) fn paired<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        state.position_order(group, solution, options, should_stop)?;
        Some(Self::from_assigned(
            PairWindowKind::PairedReassignment,
            Vec::new(),
            options,
        ))
    }

    fn from_assigned(
        kind: PairWindowKind,
        assigned: Vec<(i64, Option<usize>, usize, usize)>,
        options: ScalarAssignmentMoveOptions,
    ) -> Self {
        Self {
            kind,
            assigned,
            groups: Vec::new(),
            group_pos: 0,
            pass: RematchPass::Original,
            left_pos: 0,
            right_pos: 1,
            left_values: Vec::new(),
            right_values: Vec::new(),
            left_value_pos: 0,
            right_value_pos: 0,
            options,
        }
    }

    pub(super) fn next<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        match self.kind {
            PairWindowKind::SequenceWindow => {
                self.next_sequence_window(group, solution, state, stop_scan)
            }
            PairWindowKind::Swap => self.next_swap(group, solution, state, stop_scan),
            PairWindowKind::Rematch => self.next_rematch(group, solution, state, stop_scan),
            PairWindowKind::PairedReassignment => {
                self.next_paired(group, solution, state, stop_scan)
            }
        }
    }

    fn next_sequence_window<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < self.assigned.len() {
            let right_limit =
                (self.left_pos + self.options.max_rematch_size).min(self.assigned.len());
            while self.right_pos < right_limit {
                if stop_scan.poll() {
                    return None;
                }
                let (_, _, left_entity, left_value) = self.assigned[self.left_pos];
                let (_, _, right_entity, right_value) = self.assigned[self.right_pos];
                self.right_pos += 1;
                if left_value == right_value
                    || !stop_scan
                        .probes()
                        .legal(group, solution, left_entity, Some(right_value))
                    || !stop_scan
                        .probes()
                        .legal(group, solution, right_entity, Some(left_value))
                {
                    continue;
                }
                let edits = [
                    (left_entity, Some(right_value)),
                    (right_entity, Some(left_value)),
                ];
                if let Some(mov) = move_from_coordinates(
                    group,
                    solution,
                    state,
                    &edits,
                    "scalar_assignment_sequence_window",
                    &mut stop_scan.probes(),
                ) {
                    return Some(mov);
                }
            }
            self.left_pos += 1;
            self.right_pos = self.left_pos + 1;
        }
        None
    }

    fn next_swap<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < state.position_rows().len() {
            while self.right_pos < state.position_rows().len() {
                if stop_scan.poll() {
                    return None;
                }
                let left = state.position_rows()[self.left_pos];
                let right = state.position_rows()[self.right_pos];
                self.right_pos += 1;
                let Some(left_value) = state.current_value(left) else {
                    continue;
                };
                let Some(right_value) = state.current_value(right) else {
                    continue;
                };
                if left_value == right_value {
                    continue;
                }
                let edits = [(left, Some(right_value)), (right, Some(left_value))];
                if let Some(mov) = move_from_coordinates(
                    group,
                    solution,
                    state,
                    &edits,
                    "scalar_assignment_swap",
                    &mut stop_scan.probes(),
                ) {
                    return Some(mov);
                }
            }
            self.left_pos += 1;
            self.right_pos = self.left_pos + 1;
        }
        None
    }

    fn next_rematch<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.group_pos < self.groups.len() {
            if stop_scan.poll() {
                return None;
            }
            let entities = &self.groups[self.group_pos];
            while self.left_pos < entities.len() {
                let right_limit =
                    (self.left_pos + self.options.max_rematch_size).min(entities.len());
                while self.right_pos < right_limit {
                    if stop_scan.poll() {
                        return None;
                    }
                    let left = entities[self.left_pos];
                    let right = entities[self.right_pos];
                    let accept = self
                        .pass
                        .accepts(group, solution, &[left, right], stop_scan)?;
                    self.right_pos += 1;
                    if !accept {
                        continue;
                    }
                    let Some(left_value) = state.current_value(left) else {
                        continue;
                    };
                    let Some(right_value) = state.current_value(right) else {
                        continue;
                    };
                    if left_value == right_value
                        || !stop_scan
                            .probes()
                            .legal(group, solution, left, Some(right_value))
                        || !stop_scan
                            .probes()
                            .legal(group, solution, right, Some(left_value))
                    {
                        continue;
                    }
                    let edits = [(left, Some(right_value)), (right, Some(left_value))];
                    if let Some(mov) = move_from_coordinates(
                        group,
                        solution,
                        state,
                        &edits,
                        "scalar_assignment_rematch",
                        &mut stop_scan.probes(),
                    ) {
                        return Some(mov);
                    }
                }
                self.left_pos += 1;
                self.right_pos = self.left_pos + 1;
            }
            self.group_pos += 1;
            self.left_pos = 0;
            self.right_pos = 1;
        }
        if self.pass.replay() {
            self.group_pos = 0;
            return self.next_rematch(group, solution, state, stop_scan);
        }
        None
    }

    fn next_paired<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < state.position_rows().len() {
            let right_limit =
                (self.left_pos + self.options.max_rematch_size).min(state.position_rows().len());
            if self.left_values.is_empty() {
                let left = state.position_rows()[self.left_pos];
                stop_scan.probe();
                group.candidate_values_observed(
                    solution,
                    left,
                    self.options.value_candidate_limit,
                    &mut self.left_values,
                    || stop_scan.poll(),
                )?;
                self.left_value_pos = 0;
            }
            while self.right_pos < right_limit {
                if stop_scan.poll() {
                    return None;
                }
                if self.right_values.is_empty() {
                    let right = state.position_rows()[self.right_pos];
                    stop_scan.probe();
                    group.candidate_values_observed(
                        solution,
                        right,
                        self.options.value_candidate_limit,
                        &mut self.right_values,
                        || stop_scan.poll(),
                    )?;
                    self.right_value_pos = 0;
                }
                let left = state.position_rows()[self.left_pos];
                let right = state.position_rows()[self.right_pos];
                let Some(left_current) = state.current_value(left) else {
                    self.advance_pair();
                    continue;
                };
                let Some(right_current) = state.current_value(right) else {
                    self.advance_pair();
                    continue;
                };
                while self.left_value_pos < self.left_values.len() {
                    if stop_scan.poll() {
                        return None;
                    }
                    let left_value = self.left_values[self.left_value_pos];
                    if left_value == left_current
                        || !stop_scan
                            .probes()
                            .legal(group, solution, left, Some(left_value))
                    {
                        self.left_value_pos += 1;
                        self.right_value_pos = 0;
                        continue;
                    }
                    while self.right_value_pos < self.right_values.len() {
                        if stop_scan.poll() {
                            return None;
                        }
                        let right_value = self.right_values[self.right_value_pos];
                        self.right_value_pos += 1;
                        if right_value == right_current
                            || !stop_scan
                                .probes()
                                .legal(group, solution, right, Some(right_value))
                        {
                            continue;
                        }
                        let edits = [(left, Some(left_value)), (right, Some(right_value))];
                        if let Some(mov) = move_from_coordinates(
                            group,
                            solution,
                            state,
                            &edits,
                            "scalar_assignment_pair_reassignment",
                            &mut stop_scan.probes(),
                        ) {
                            return Some(mov);
                        }
                    }
                    self.left_value_pos += 1;
                    self.right_value_pos = 0;
                }
                self.advance_pair();
            }
            self.left_pos += 1;
            self.right_pos = self.left_pos + 1;
            self.left_values.clear();
            self.left_value_pos = 0;
        }
        None
    }

    fn advance_pair(&mut self) {
        self.right_pos += 1;
        self.right_values.clear();
        self.left_value_pos = 0;
        self.right_value_pos = 0;
    }
}
