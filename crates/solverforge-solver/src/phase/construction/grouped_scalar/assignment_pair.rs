use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::{check_chunk, order_candidates, ScalarAssignmentMoveOptions};
use super::assignment_cycle::RematchPass;
use super::assignment_path::move_from_edits;
use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::CompoundScalarMove;
use solverforge_core::fast_hash::FastMap;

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
            assigned.sort_unstable();
            order_candidates(&mut assigned, options);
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
        // Filter the canonical order before rotating each bucket independently.
        let rows = state.position_rows();
        let split = rows.len() - options.entity_offset % rows.len().max(1);
        for (i, &entity_index) in rows[split..].iter().chain(&rows[..split]).enumerate() {
            check_chunk(i, should_stop)?;
            by_sequence
                .entry(state.recorded_sequence_key(entity_index))
                .or_default()
                .push(entity_index);
        }
        if should_stop() {
            return None;
        }
        let mut sequence_keys = by_sequence.keys().copied().collect::<Vec<_>>();
        sequence_keys.sort_unstable();
        order_candidates(&mut sequence_keys, options);
        let mut groups = Vec::with_capacity(sequence_keys.len());
        for (i, sequence_key) in sequence_keys.into_iter().enumerate() {
            check_chunk(i, should_stop)?;
            let Some(mut entities) = by_sequence.remove(&sequence_key) else {
                continue;
            };
            order_candidates(&mut entities, options);
            groups.push(entities);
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
        stop_scan: &mut impl FnMut() -> bool,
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
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < self.assigned.len() {
            let right_limit =
                (self.left_pos + self.options.max_rematch_size).min(self.assigned.len());
            while self.right_pos < right_limit {
                if stop_scan() {
                    return None;
                }
                let (_, _, left_entity, left_value) = self.assigned[self.left_pos];
                let (_, _, right_entity, right_value) = self.assigned[self.right_pos];
                self.right_pos += 1;
                if left_value == right_value
                    || !group.value_is_legal(solution, left_entity, Some(right_value))
                    || !group.value_is_legal(solution, right_entity, Some(left_value))
                {
                    continue;
                }
                let edits = [
                    (left_entity, Some(right_value)),
                    (right_entity, Some(left_value)),
                ];
                if !state.assignment_feasible_after_edits(group, solution, &edits) {
                    continue;
                }
                let scalar_edits = [
                    group.edit(left_entity, Some(right_value)),
                    group.edit(right_entity, Some(left_value)),
                ];
                if let Some(mov) = move_from_edits(
                    group,
                    solution,
                    &scalar_edits,
                    "scalar_assignment_sequence_window",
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
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < state.position_rows().len() {
            while self.right_pos < state.position_rows().len() {
                if stop_scan() {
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
                if !state.assignment_feasible_after_edits(group, solution, &edits) {
                    continue;
                }
                let scalar_edits = [
                    group.edit(left, Some(right_value)),
                    group.edit(right, Some(left_value)),
                ];
                if let Some(mov) =
                    move_from_edits(group, solution, &scalar_edits, "scalar_assignment_swap")
                {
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
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.group_pos < self.groups.len() {
            if stop_scan() {
                return None;
            }
            let entities = &self.groups[self.group_pos];
            while self.left_pos < entities.len() {
                let right_limit =
                    (self.left_pos + self.options.max_rematch_size).min(entities.len());
                while self.right_pos < right_limit {
                    if stop_scan() {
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
                        || !group.value_is_legal(solution, left, Some(right_value))
                        || !group.value_is_legal(solution, right, Some(left_value))
                    {
                        continue;
                    }
                    let edits = [(left, Some(right_value)), (right, Some(left_value))];
                    if !state.assignment_feasible_after_edits(group, solution, &edits) {
                        continue;
                    }
                    let scalar_edits = [
                        group.edit(left, Some(right_value)),
                        group.edit(right, Some(left_value)),
                    ];
                    if let Some(mov) =
                        move_from_edits(group, solution, &scalar_edits, "scalar_assignment_rematch")
                    {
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
        stop_scan: &mut impl FnMut() -> bool,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        while self.left_pos < state.position_rows().len() {
            let right_limit =
                (self.left_pos + self.options.max_rematch_size).min(state.position_rows().len());
            if self.left_values.is_empty() {
                let left = state.position_rows()[self.left_pos];
                self.left_values =
                    group.candidate_values(solution, left, self.options.value_candidate_limit);
                self.left_value_pos = 0;
            }
            while self.right_pos < right_limit {
                if stop_scan() {
                    return None;
                }
                if self.right_values.is_empty() {
                    let right = state.position_rows()[self.right_pos];
                    self.right_values =
                        group.candidate_values(solution, right, self.options.value_candidate_limit);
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
                    if stop_scan() {
                        return None;
                    }
                    let left_value = self.left_values[self.left_value_pos];
                    if left_value == left_current
                        || !group.value_is_legal(solution, left, Some(left_value))
                    {
                        self.left_value_pos += 1;
                        self.right_value_pos = 0;
                        continue;
                    }
                    while self.right_value_pos < self.right_values.len() {
                        if stop_scan() {
                            return None;
                        }
                        let right_value = self.right_values[self.right_value_pos];
                        self.right_value_pos += 1;
                        if right_value == right_current
                            || !group.value_is_legal(solution, right, Some(right_value))
                        {
                            continue;
                        }
                        let edits = [(left, Some(left_value)), (right, Some(right_value))];
                        if !state.assignment_feasible_after_edits(group, solution, &edits) {
                            continue;
                        }
                        let scalar_edits = [
                            group.edit(left, Some(left_value)),
                            group.edit(right, Some(right_value)),
                        ];
                        if let Some(mov) = move_from_edits(
                            group,
                            solution,
                            &scalar_edits,
                            "scalar_assignment_pair_reassignment",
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
