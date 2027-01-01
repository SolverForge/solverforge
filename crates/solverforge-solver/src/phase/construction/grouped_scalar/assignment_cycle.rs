use super::assignment_stream::Discovery;
use solverforge_core::domain::PlanningSolution;

use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_state::ScalarAssignmentState;
use super::move_build::move_from_window;
use crate::builder::ScalarAssignmentBinding;
use crate::heuristic::r#move::{CompoundScalarEdit, CompoundScalarMove};

#[cfg(test)]
mod tests;

// Position keys describe ordering, not symmetry. On guided turns visit
// mixed positions first, then replay only skipped coordinates in order.
// Keep no candidate buffer and check legality just once per coordinate.
pub(super) enum RematchPass {
    Original,
    Mixed { deferred: bool },
    Same,
}

impl RematchPass {
    pub(super) fn new<S>(
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
    ) -> Self {
        if state.guide_penalties && group.has_position_metadata() {
            Self::Mixed { deferred: false }
        } else {
            Self::Original
        }
    }

    pub(super) fn accepts<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        rows: &[usize],
        stop: &mut impl Discovery,
    ) -> Option<bool> {
        if matches!(self, Self::Original) {
            return Some(true);
        }
        let first = group.position_key(solution, rows[0]);
        let mut same = first.is_some();
        for (i, &row) in rows[1..].iter().enumerate() {
            if i != 0 && stop.poll() {
                return None;
            }
            if group.position_key(solution, row) != first {
                same = false;
                break;
            }
        }
        if let Self::Mixed { deferred } = self {
            *deferred |= same;
            Some(!same)
        } else {
            Some(same)
        }
    }

    pub(super) fn replay(&mut self) -> bool {
        if matches!(self, Self::Mixed { deferred: true }) {
            *self = Self::Same;
            return true;
        }
        false
    }
}

enum CycleWindowKind {
    AugmentingRematch,
    EjectionReinsert,
}

pub(super) struct CycleWindowCursor {
    kind: CycleWindowKind,
    pass: RematchPass,
    start: usize,
    len: usize,
    variant: usize,
    max_len: usize,
    options: ScalarAssignmentMoveOptions,
}

impl CycleWindowCursor {
    pub(super) fn augmenting<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let entities = state.position_order(group, solution, options, should_stop)?;
        let max_len = options.max_rematch_size.min(entities.len()).max(2);
        Some(Self {
            kind: CycleWindowKind::AugmentingRematch,
            pass: RematchPass::new(state, group),
            start: 0,
            len: 3,
            variant: 0,
            max_len,
            options,
        })
    }

    pub(super) fn ejection<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
    ) -> Option<Self> {
        let entities = state.position_order(group, solution, options, should_stop)?;
        let max_len = options.max_rematch_size.min(entities.len()).max(2);
        Some(Self {
            kind: CycleWindowKind::EjectionReinsert,
            pass: RematchPass::Original,
            start: 0,
            len: 2,
            variant: 0,
            max_len,
            options,
        })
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
        let order = state
            .positions
            .take()
            .expect("cycle opens the shared position order");
        let result = match self.kind {
            CycleWindowKind::AugmentingRematch => {
                self.next_augmenting_rematch(group, solution, state, &order.entities, stop_scan)
            }
            CycleWindowKind::EjectionReinsert => {
                self.next_ejection(group, solution, state, &order.entities, stop_scan)
            }
        };
        state.positions = Some(order);
        result
    }

    fn next_augmenting_rematch<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        entities: &[usize],
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        if self.max_len < 3 {
            return None;
        }
        while self.start < entities.len() {
            while self.len <= self.max_len {
                if stop_scan.poll() {
                    return None;
                }
                if self.start + self.len > entities.len() {
                    break;
                }
                let window = &entities[self.start..self.start + self.len];
                if self.variant == 0 && !self.pass.accepts(group, solution, window, stop_scan)? {
                    self.len += 1;
                    continue;
                }
                while self.variant < 2 {
                    if stop_scan.poll() {
                        return None;
                    }
                    let direction = if self.variant == 0 { 1 } else { self.len - 1 };
                    let mut edits = Vec::with_capacity(self.len);
                    for (offset, &entity_index) in window.iter().enumerate() {
                        if stop_scan.poll() {
                            return None;
                        }
                        let source_entity = window[(offset + direction) % self.len];
                        let Some(value) = state.current_value(source_entity) else {
                            edits.clear();
                            break;
                        };
                        if state.current_value(entity_index) != Some(value) {
                            edits.push(group.target().compound_edit(entity_index, Some(value)));
                        }
                    }
                    self.variant += 1;
                    if edits.len() < 2 {
                        continue;
                    }
                    if let Some(mov) = move_from_window(
                        group,
                        solution,
                        state,
                        edits,
                        "scalar_assignment_augmenting_rematch",
                        &mut stop_scan.probes(),
                    ) {
                        return Some(mov);
                    }
                }
                self.len += 1;
                self.variant = 0;
            }
            self.start += 1;
            self.len = 3;
            self.variant = 0;
        }
        if self.pass.replay() {
            self.start = 0;
            return self.next_augmenting_rematch(group, solution, state, entities, stop_scan);
        }
        None
    }

    fn next_ejection<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        state: &mut ScalarAssignmentState,
        entities: &[usize],
        stop_scan: &mut impl Discovery,
    ) -> Option<CompoundScalarMove<'a, S>>
    where
        S: PlanningSolution,
    {
        let attempt_count = self.options.max_depth.max(1);
        while self.start < entities.len() {
            while self.len <= self.max_len {
                if stop_scan.poll() {
                    return None;
                }
                if self.start + self.len > entities.len() {
                    break;
                }
                let window = &entities[self.start..self.start + self.len];
                let mut required = false;
                for &entity in window {
                    if stop_scan.poll() {
                        return None;
                    }
                    if state.is_required(entity) {
                        required = true;
                        break;
                    }
                }
                if !required {
                    self.len += 1;
                    self.variant = 0;
                    continue;
                }
                while self.variant < attempt_count {
                    if stop_scan.poll() {
                        return None;
                    }
                    let attempt = self.variant;
                    let edits = ejection_reinsert_edits(
                        group,
                        solution,
                        state,
                        window,
                        attempt,
                        self.options,
                        stop_scan,
                    )?;
                    self.variant += 1;
                    if edits.len() < 2 {
                        continue;
                    }
                    if let Some(mov) = move_from_window(
                        group,
                        solution,
                        state,
                        edits,
                        "scalar_assignment_ejection_reinsert",
                        &mut stop_scan.probes(),
                    ) {
                        return Some(mov);
                    }
                }
                self.len += 1;
                self.variant = 0;
            }
            self.start += 1;
            self.len = 2;
            self.variant = 0;
        }
        None
    }
}

fn ejection_reinsert_edits<'a, S>(
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    window: &[usize],
    attempt: usize,
    options: ScalarAssignmentMoveOptions,
    stop_scan: &mut impl Discovery,
) -> Option<Vec<CompoundScalarEdit<'a, S>>>
where
    S: PlanningSolution,
{
    let mut edits = Vec::with_capacity(window.len());
    for &entity in window {
        if stop_scan.poll() {
            return None;
        }
        edits.push(group.target().compound_edit(entity, None));
    }
    let mut values = Vec::new();
    for offset in 0..window.len() {
        if stop_scan.poll() {
            return None;
        }
        let position = (attempt % window.len() + offset) % window.len();
        let entity = window[position];
        stop_scan.probe();
        group.candidate_values_observed(
            solution,
            entity,
            options.value_candidate_limit,
            &mut values,
            || stop_scan.poll(),
        )?;
        let mut found = false;
        for value_offset in 0..values.len() {
            if stop_scan.poll() {
                return None;
            }
            let value = values[(attempt % values.len() + value_offset) % values.len()];
            edits[position].to_value = Some(value);
            if state.reinsert_value_allowed(
                group,
                solution,
                &edits,
                entity,
                value,
                &mut stop_scan.probes(),
            ) {
                found = true;
                break;
            }
        }
        if !found {
            edits[position].to_value = None;
            if state.is_required(entity) {
                edits.clear();
                return Some(edits);
            }
        }
    }
    let mut kept = 0;
    for index in 0..edits.len() {
        if stop_scan.poll() {
            return None;
        }
        let edit = &edits[index];
        if state.current_value(edit.entity_index) != edit.to_value {
            if kept != index {
                edits.swap(kept, index);
            }
            kept += 1;
        }
    }
    edits.truncate(kept);
    Some(edits)
}
