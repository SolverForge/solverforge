use super::assignment_stream::{Discovery, Scan};
use solverforge_core::fast_hash::FastMap;

use super::assignment_state::ScalarAssignmentState;
use crate::builder::ScalarAssignmentBinding;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};

#[cfg(test)]
mod tests;

pub(super) trait BlockerControl: Discovery {
    fn poll_batch(&mut self) -> bool;
}

impl<D: Discovery, const INTERVAL: usize> BlockerControl for Scan<'_, D, INTERVAL> {
    fn poll_batch(&mut self) -> bool {
        // The sort already batches comparisons. Don't amortize its polls twice.
        self.cancelled = self.cancelled || self.control.poll();
        self.cancelled
    }
}

#[cfg(test)]
impl<F: FnMut() -> bool> BlockerControl for F {
    fn poll_batch(&mut self) -> bool {
        self()
    }
}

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
        control: &mut impl BlockerControl,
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
        self.scan_rule_blockers(state, group, solution, entity, value, control, |_| true)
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
        control: &mut impl BlockerControl,
    ) -> Option<bool> {
        // A missing verdict means cancellation, never an empty blocker set.
        if !group.has_assignment_rule() {
            sort_observed(blockers, Ord::cmp, || control.poll_batch())?;
            return Some(
                !blockers.is_empty()
                    || control.probes().legal(group, solution, entity, Some(value)),
            );
        }
        // A legal neighbor may be a staged window anchor. Treating it as a
        // blocker can spend the only rematch on a row that must not move.
        let capacity_count = blockers.len();
        let _ = self.scan_rule_blockers(state, group, solution, entity, value, control, |row| {
            blockers.push(row);
            false
        })?;
        let allowed = blockers.len() == capacity_count;
        sort_observed(blockers, Ord::cmp, || control.poll_batch())?;
        if blockers.len() <= GENERATION_POLL_INTERVAL {
            blockers.dedup();
        } else {
            let mut unique = 1;
            for read in 1..blockers.len() {
                if control.poll() {
                    return None;
                }
                if blockers[read] != blockers[unique - 1] {
                    blockers[unique] = blockers[read];
                    unique += 1;
                }
            }
            blockers.truncate(unique);
        }
        Some(allowed)
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_rule_blockers<S>(
        &self,
        state: &ScalarAssignmentState,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        entity: usize,
        value: usize,
        control: &mut impl Discovery,
        mut stop_at: impl FnMut(usize) -> bool,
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
                        && stop_at(row)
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
