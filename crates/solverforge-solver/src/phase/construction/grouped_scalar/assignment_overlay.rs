use super::super::assignment_stream::{Discovery, Probes, Scan};
use super::{ScalarAssignmentBinding, ScalarAssignmentState};
use crate::heuristic::r#move::CompoundScalarEdit;
use solverforge_core::fast_hash::{FastMap, FastSet};

#[derive(Default)]
pub(super) struct OverlayScratch {
    targets: FastSet<usize>,
    changed: FastMap<usize, Option<usize>>,
    capacity_deltas: FastMap<usize, isize>,
    arrivals: FastMap<(usize, usize), Vec<usize>>,
    rows: Vec<Vec<usize>>,
    checked: Vec<(usize, usize)>,
}

impl ScalarAssignmentState {
    #[cfg(test)]
    pub(in super::super) fn assignment_feasible_after_edits<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: &[(usize, Option<usize>)],
    ) -> bool {
        self.coordinates_feasible(group, solution, edits, &mut Probes::default())
    }

    pub(in super::super) fn coordinates_feasible<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: &[(usize, Option<usize>)],
        probes: &mut Probes<'_>,
    ) -> bool {
        self.final_edits_feasible(group, solution, || edits.iter().copied(), probes)
    }

    pub(in super::super) fn scalar_edits_feasible<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        edits: &[CompoundScalarEdit<'a, S>],
        probes: &mut Probes<'_>,
    ) -> bool {
        self.final_edits_feasible(
            group,
            solution,
            || edits.iter().map(|edit| (edit.entity_index, edit.to_value)),
            probes,
        )
    }

    pub(in super::super) fn window_feasible<'a, S>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        edits: &[CompoundScalarEdit<'a, S>],
        control: &mut impl Discovery,
    ) -> Option<bool> {
        let mut scan = Scan::<_, { crate::phase::control::GENERATION_POLL_INTERVAL }>::new(control);
        let valid = self.final_edits_feasible(
            group,
            solution,
            || edits.iter().map(|edit| (edit.entity_index, edit.to_value)),
            &mut scan,
        );
        (!scan.cancelled).then_some(valid)
    }

    fn final_edits_feasible<S, I: Iterator<Item = (usize, Option<usize>)>>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: impl Fn() -> I,
        control: &mut impl Discovery,
    ) -> bool {
        let mut overlay = std::mem::take(&mut self.overlay);
        let feasible = overlay.prepare(self, group, solution, edits(), true, control)
            && overlay.capacity_feasible(self, control)
            && overlay.rules_feasible(self, group, solution, edits(), control);
        self.overlay = overlay;
        feasible
    }
}

impl ScalarAssignmentState {
    pub(in super::super) fn reinsert_value_allowed<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: &[CompoundScalarEdit<'_, S>],
        entity: usize,
        value: usize,
        probes: &mut Probes<'_>,
    ) -> bool {
        let mut overlay = std::mem::take(&mut self.overlay);
        let allowed = overlay.prepare(
            self,
            group,
            solution,
            edits.iter().map(|edit| (edit.entity_index, edit.to_value)),
            false,
            probes,
        ) && overlay.reinsert_allowed(self, group, solution, entity, value, probes);
        self.overlay = overlay;
        allowed
    }
}

impl OverlayScratch {
    #[cfg(test)]
    pub(super) fn rule_scratch_len(&self) -> usize {
        self.checked.len()
    }

    fn prepare<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: impl IntoIterator<Item = (usize, Option<usize>)>,
        final_assignment: bool,
        control: &mut impl Discovery,
    ) -> bool {
        self.targets.clear();
        self.changed.clear();
        self.capacity_deltas.clear();
        self.checked.clear();
        for (_, mut row) in self.arrivals.drain() {
            row.clear();
            self.rows.push(row);
        }
        for (entity, next) in edits {
            if control.poll()
                || entity >= state.rows.len()
                || !self.targets.insert(entity)
                || (final_assignment && next.is_none() && state.is_required(entity))
                || !control.probes().legal(group, solution, entity, next)
            {
                return false;
            }
            let previous = state.current_value(entity);
            if let Some(key) = state.rows[entity].capacity() {
                *self.capacity_deltas.entry(key).or_default() -= 1;
            }
            if let Some(key) = next.and_then(|v| group.capacity_key(solution, entity, v)) {
                *self.capacity_deltas.entry(key).or_default() += 1;
            }
            if previous == next {
                continue;
            }
            self.changed.insert(entity, next);
            if let Some(value) = next {
                if let Some(sequence) = group.sequence_key(solution, entity, value) {
                    self.arrivals
                        .entry((value, sequence))
                        .or_insert_with(|| self.rows.pop().unwrap_or_default())
                        .push(entity);
                }
            }
        }
        true
    }

    fn reinsert_allowed<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        probes: &mut Probes<'_>,
    ) -> bool {
        if let Some(key) = group.capacity_key(solution, entity, value) {
            let count = state.occupancy.get(&key).map_or(0, |members| members.len());
            let delta = self.capacity_deltas.get(&key).copied().unwrap_or(0);
            if count.checked_add_signed(delta).is_none_or(|n| n > 1) {
                return false;
            }
        }
        if !group.has_assignment_rule() {
            return true;
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return true;
        };
        if let Some(previous) = sequence.checked_sub(1) {
            for left in self.members(state, value, previous).flatten() {
                if left != entity
                    && !probes.edge_allowed(group, solution, left, value, entity, value)
                {
                    return false;
                }
            }
        }
        if let Some(next) = sequence.checked_add(1) {
            for right in self.members(state, value, next).flatten() {
                if right != entity
                    && !probes.edge_allowed(group, solution, entity, value, right, value)
                {
                    return false;
                }
            }
        }
        true
    }

    fn capacity_feasible(
        &self,
        state: &ScalarAssignmentState,
        control: &mut impl Discovery,
    ) -> bool {
        self.capacity_deltas.iter().all(|(key, delta)| {
            if control.poll() {
                return false;
            }
            let count = state.occupancy.get(key).map_or(0, |members| members.len());
            count.checked_add_signed(*delta).is_some_and(|n| n <= 1)
        })
    }

    // Keep departures visible to the scan budget even if a whole bucket leaves.
    fn members<'a>(
        &'a self,
        state: &'a ScalarAssignmentState,
        value: usize,
        sequence: usize,
    ) -> impl Iterator<Item = Option<usize>> + 'a {
        state
            .assigned_by_sequence
            .get(&(value, sequence))
            .into_iter()
            .flatten()
            .copied()
            .map(|entity| (!self.changed.contains_key(&entity)).then_some(entity))
            .chain(
                self.arrivals
                    .get(&(value, sequence))
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Some),
            )
    }

    fn rules_feasible<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        edits: impl Iterator<Item = (usize, Option<usize>)>,
        control: &mut impl Discovery,
    ) -> bool {
        if !group.has_assignment_rule() {
            return true;
        }
        let mut checked = std::mem::take(&mut self.checked);
        let mut feasible = true;
        'edits: for (entity, next) in edits {
            if control.poll() {
                feasible = false;
                break;
            }
            for (membership, value) in [state.current_value(entity), next].into_iter().enumerate() {
                let Some(value) = value else {
                    continue;
                };
                let sequence = if membership == 0 {
                    state.recorded_sequence_key(entity)
                } else {
                    group.sequence_key(solution, entity, value)
                };
                let Some(sequence) = sequence else {
                    continue;
                };
                let edges = [
                    sequence.checked_sub(1).map(|left| (left, sequence)),
                    sequence.checked_add(1).map(|right| (sequence, right)),
                ];
                'edge: for (left_sequence, right_sequence) in edges.into_iter().flatten() {
                    // Each final row belongs to one (value, sequence) slot.
                    // Its ordered pairs can recur only on this same boundary.
                    let boundary = (value, left_sequence);
                    for &entry in &checked {
                        if control.poll() {
                            feasible = false;
                            break 'edits;
                        }
                        if entry == boundary {
                            continue 'edge;
                        }
                    }
                    let mut populated = false;
                    for left in self.members(state, value, left_sequence) {
                        if control.poll() {
                            feasible = false;
                            break 'edits;
                        }
                        let Some(left) = left else { continue };
                        for right in self.members(state, value, right_sequence) {
                            if control.poll() {
                                feasible = false;
                                break 'edits;
                            }
                            let Some(right) = right else { continue };
                            if left == right {
                                continue;
                            }
                            populated = true;
                            if !control
                                .probes()
                                .edge_allowed(group, solution, left, value, right, value)
                            {
                                feasible = false;
                                break 'edits;
                            }
                        }
                    }
                    if populated {
                        checked.push(boundary);
                    }
                }
            }
        }
        self.checked = checked;
        feasible
    }
}
