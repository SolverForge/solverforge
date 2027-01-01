use super::assignment_stream::Discovery;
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
}

impl AssignmentPathOverlay {
    pub(super) fn clear(&mut self) {
        self.changed.clear();
        self.journal.clear();
        self.frame = 0;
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
        control: &mut impl Discovery,
    ) -> Option<bool> {
        self.capacity_blockers(state, group, solution, entity, value, blockers, control)?;
        self.complete_blockers(state, group, solution, entity, value, blockers, control)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn capacity_blockers<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        blockers: &mut Vec<usize>,
        control: &mut impl Discovery,
    ) -> Option<()> {
        blockers.clear();
        self.scan_capacity(state, group, solution, entity, value, control, |row| {
            blockers.push(row);
        })
    }

    pub(super) fn first_window_blocker<S>(
        &mut self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        control: &mut impl Discovery,
    ) -> Option<Option<usize>> {
        if control.poll() {
            return None;
        }
        let mut minimum = None;
        self.scan_capacity(state, group, solution, entity, value, control, |row| {
            minimum = Some(minimum.map_or(row, |best: usize| best.min(row)));
        })?;
        if minimum.is_some() {
            return Some(minimum);
        }
        self.first_rule_blocker(state, group, solution, entity, value, control)
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_capacity<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        control: &mut impl Discovery,
        mut visit: impl FnMut(usize),
    ) -> Option<()> {
        if let Some(key) = group.capacity_key(solution, entity, value) {
            let _ = self.scan_rows(
                state,
                state.capacity_occupants(key),
                entity,
                control,
                |row, current, _, _| {
                    if current.is_some_and(|current| {
                        group.capacity_key(solution, row, current) == Some(key)
                    }) {
                        visit(row);
                    }
                    false
                },
            )?;
        }
        Some(())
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
        control: &mut impl Discovery,
    ) -> Option<bool> {
        // A missing verdict means cancellation, never an empty blocker set.
        if !group.has_assignment_rule() {
            blockers.sort_unstable();
            return Some(
                !blockers.is_empty()
                    || control.probes().legal(group, solution, entity, Some(value)),
            );
        }
        if self
            .first_rule_blocker(state, group, solution, entity, value, control)?
            .is_none()
        {
            blockers.sort_unstable();
            return Some(true);
        }
        let sequence = group.sequence_key(solution, entity, value)?;
        for adjacent in [sequence.checked_sub(1), sequence.checked_add(1)]
            .into_iter()
            .flatten()
        {
            let _ = self.scan_rows(
                state,
                state.sequence_members(value, adjacent),
                entity,
                control,
                |row, current, indexed, _| {
                    if Self::is_member(group, solution, row, current, value, adjacent, indexed) {
                        blockers.push(row);
                    }
                    false
                },
            )?;
        }
        blockers.sort_unstable();
        blockers.dedup();
        Some(false)
    }

    fn first_rule_blocker<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        control: &mut impl Discovery,
    ) -> Option<Option<usize>> {
        if !group.has_assignment_rule() {
            return Some(None);
        }
        let Some(sequence) = group.sequence_key(solution, entity, value) else {
            return Some(None);
        };
        for adjacent in [sequence.checked_sub(1), sequence.checked_add(1)]
            .into_iter()
            .flatten()
        {
            let blocker = self.scan_rows(
                state,
                state.sequence_members(value, adjacent),
                entity,
                control,
                |row, current, indexed, control| {
                    if !Self::is_member(group, solution, row, current, value, adjacent, indexed) {
                        return false;
                    }
                    let (left, right) = if adjacent < sequence {
                        (row, entity)
                    } else {
                        (entity, row)
                    };
                    !control
                        .probes()
                        .edge_allowed(group, solution, left, value, right, value)
                },
            )?;
            if blocker.is_some() {
                return Some(blocker);
            }
        }
        Some(None)
    }

    fn is_member<S>(
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        row: usize,
        current: Option<usize>,
        value: usize,
        sequence: usize,
        indexed: bool,
    ) -> bool {
        current == Some(value)
            && (indexed || group.sequence_key(solution, row, value) == Some(sequence))
    }

    // Preserve index order before overlay additions. Even a single changed row
    // can require scanning a whole bucket to exclude a duplicate.
    fn scan_rows<D: Discovery>(
        &self,
        state: &ScalarAssignmentState,
        indexed: &[usize],
        entity: usize,
        control: &mut D,
        mut matches: impl FnMut(usize, Option<usize>, bool, &mut D) -> bool,
    ) -> Option<Option<usize>> {
        for &row in indexed {
            if control.poll() {
                return None;
            }
            if row != entity && matches(row, self.current_value(state, row), true, control) {
                return Some(Some(row));
            }
        }
        'changed: for (&row, &current) in &self.changed {
            if control.poll() {
                return None;
            }
            if row == entity {
                continue;
            }
            for &existing in indexed {
                if control.poll() {
                    return None;
                }
                if row == existing {
                    continue 'changed;
                }
            }
            if matches(row, current, false, control) {
                return Some(Some(row));
            }
        }
        Some(None)
    }
}
