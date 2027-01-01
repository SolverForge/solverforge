use super::assignment_stream::Probes;
use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;

pub(super) struct PathMark {
    start: usize,
    parent: usize,
}

#[derive(Default)]
pub(super) struct AssignmentPathOverlay {
    changed: FastMap<usize, Option<usize>>,
    frame: usize,
    journal: Vec<(usize, Option<Option<usize>>)>,
    members: Vec<usize>,
}

impl AssignmentPathOverlay {
    pub(super) fn clear(&mut self) {
        self.changed.clear();
        self.journal.clear();
        self.frame = 0;
        self.members.clear();
    }

    #[cfg(test)]
    pub(super) fn touch_count(&self) -> usize {
        self.journal.len()
    }

    pub(super) fn checkpoint(&mut self) -> PathMark {
        let start = self.journal.len();
        let parent = std::mem::replace(&mut self.frame, start);
        PathMark { start, parent }
    }

    pub(super) fn current_value(
        &self,
        state: &ScalarAssignmentState,
        entity: usize,
    ) -> Option<usize> {
        self.changed
            .get(&entity)
            .copied()
            .unwrap_or_else(|| state.current_value(entity))
    }

    pub(super) fn set_value(
        &mut self,
        state: &ScalarAssignmentState,
        entity: usize,
        value: Option<usize>,
    ) {
        if self.current_value(state, entity) == value {
            return;
        }
        let previous = self.changed.insert(entity, value);
        // First touch per frame, even when an ancestor edited the same row.
        if previous.is_none()
            || !self.journal[self.frame..]
                .iter()
                .any(|&(row, _)| row == entity)
        {
            self.journal.push((entity, previous));
        }
    }

    pub(super) fn rollback(&mut self, checkpoint: PathMark) {
        self.frame = checkpoint.parent;
        while self.journal.len() > checkpoint.start {
            let (entity, previous) = self.journal.pop().expect("journal length was checked");
            match previous {
                Some(value) => {
                    self.changed.insert(entity, value);
                }
                None => {
                    self.changed.remove(&entity);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn blockers<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
        probes: &mut Probes<'_>,
    ) -> Option<bool> {
        self.capacity_blockers(state, group, solution, entity, value, blockers);
        self.complete_blockers(state, group, solution, entity, value, blockers, probes)
    }

    pub(super) fn capacity_blockers<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
    ) {
        blockers.clear();
        if let Some(key) = group.capacity_key(solution, entity, value) {
            for occupant in state.capacity_occupants(key) {
                if *occupant != entity
                    && self.current_value(state, *occupant).is_some_and(|current| {
                        group.capacity_key(solution, *occupant, current) == Some(key)
                    })
                {
                    blockers.push(*occupant);
                }
            }
            for (changed, next) in &self.changed {
                if *changed == entity
                    || state.capacity_occupants(key).contains(changed)
                    || !next.is_some_and(|next| {
                        group.capacity_key(solution, *changed, next) == Some(key)
                    })
                {
                    continue;
                }
                blockers.push(*changed);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn complete_blockers<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
        probes: &mut Probes<'_>,
    ) -> Option<bool> {
        let verdict =
            self.push_rule_blockers(state, group, solution, entity, value, blockers, probes);
        blockers.sort_unstable();
        blockers.dedup();
        verdict
    }

    pub(super) fn assignment_allowed<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        probes: &mut Probes<'_>,
    ) -> bool {
        probes.legal(group, solution, entity, Some(value))
            && self.rule_allows(state, group, solution, entity, value, probes)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_rule_blockers<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
        probes: &mut Probes<'_>,
    ) -> Option<bool> {
        if !group.has_assignment_rule() {
            return None;
        }
        if self.rule_allows(state, group, solution, entity, value, probes) {
            return Some(true);
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return Some(false);
        };
        for adjacent in [sequence.checked_sub(1), sequence.checked_add(1)]
            .into_iter()
            .flatten()
        {
            self.collect_members(state, group, solution, value, adjacent);
            blockers.extend(
                self.members
                    .iter()
                    .copied()
                    .filter(|blocker| *blocker != entity),
            );
        }
        Some(false)
    }

    fn rule_allows<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        probes: &mut Probes<'_>,
    ) -> bool {
        self.first_rule_blocker(state, group, solution, entity, value, probes)
            .is_none()
    }

    pub(super) fn first_rule_blocker<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        probes: &mut Probes<'_>,
    ) -> Option<usize> {
        if !group.has_assignment_rule() {
            return None;
        }
        let sequence = group.sequence_key(solution, entity, value)?;
        if let Some(previous) = sequence.checked_sub(1) {
            self.collect_members(state, group, solution, value, previous);
            if let Some(row) = self.members.iter().copied().find(|&left| {
                left != entity && !probes.edge_allowed(group, solution, left, value, entity, value)
            }) {
                return Some(row);
            }
        }
        if let Some(next) = sequence.checked_add(1) {
            self.collect_members(state, group, solution, value, next);
            if let Some(row) = self.members.iter().copied().find(|&right| {
                right != entity
                    && !probes.edge_allowed(group, solution, entity, value, right, value)
            }) {
                return Some(row);
            }
        }
        None
    }

    fn collect_members<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        value: usize,
        sequence: usize,
    ) {
        let changed = &self.changed;
        let members = &mut self.members;
        members.clear();
        for entity in state.sequence_members(value, sequence) {
            if changed
                .get(entity)
                .copied()
                .unwrap_or_else(|| state.current_value(*entity))
                == Some(value)
            {
                members.push(*entity);
            }
        }
        for (entity, next) in &self.changed {
            if state.sequence_members(value, sequence).contains(entity)
                || *next != Some(value)
                || group.sequence_key(solution, *entity, value) != Some(sequence)
            {
                continue;
            }
            members.push(*entity);
        }
    }
}
