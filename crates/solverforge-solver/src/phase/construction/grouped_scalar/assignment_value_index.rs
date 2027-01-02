use super::assignment_candidate::ScalarAssignmentMoveOptions;
use super::assignment_state::ScalarAssignmentState;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// Rotated traversal coordinates. Membership lives only in the committed base.
#[derive(Default)]
pub(super) struct AssignedValueSequenceIndex {
    pub(super) values: TraversalAxis,
    pub(super) target: Option<usize>,
    pub(super) sequence_keys: TraversalAxis,
}

// The canonical keys are lent to one cursor at a time. Track how many of
// them are absent from the live map: zero missing plus equal lengths is
// exact even when a batch retracts and restores keys or replaces one key.
#[derive(Default)]
pub(super) struct TraversalAxis {
    keys: Vec<usize>,
    origin: usize,
    missing: usize,
    #[cfg(test)]
    pub(super) refills: usize,
}

impl TraversalAxis {
    fn insert(&mut self, counts: &mut BTreeMap<usize, usize>, key: usize) {
        let count = counts.entry(key).or_default();
        if *count == 0 && self.missing != 0 && self.keys.binary_search(&key).is_ok() {
            self.missing -= 1;
        }
        *count += 1;
    }

    fn remove(&mut self, counts: &mut BTreeMap<usize, usize>, key: usize) {
        let count = counts.get_mut(&key).expect("occupied coordinate");
        *count -= 1;
        if *count == 0 {
            counts.remove(&key);
            self.missing += usize::from(self.keys.binary_search(&key).is_ok());
        }
    }

    fn prepare(
        &mut self,
        counts: &BTreeMap<usize, usize>,
        offset: usize,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        use crate::phase::control::GENERATION_POLL_INTERVAL;
        if self.missing != 0 || self.keys.len() != counts.len() {
            self.keys.clear();
            self.missing = 0;
            #[cfg(test)]
            {
                self.refills += 1;
            }
            let mut keys = counts.keys().copied();
            while keys.len() != 0 {
                if stop() {
                    self.keys.clear();
                    return None;
                }
                self.keys
                    .extend(keys.by_ref().take(GENERATION_POLL_INTERVAL));
            }
        }
        self.origin = offset % self.keys.len().max(1);
        Some(())
    }

    pub(super) fn len(&self) -> usize {
        self.keys.len()
    }

    pub(super) fn canonical(&self) -> &[usize] {
        &self.keys
    }

    pub(super) fn position(&self, key: usize) -> Option<usize> {
        let pos = self.keys.binary_search(&key).ok()?;
        Some(if pos < self.origin {
            self.len() - self.origin + pos
        } else {
            pos - self.origin
        })
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &usize> {
        let (head, tail) = self.keys.split_at(self.origin);
        tail.iter().chain(head)
    }

    pub(super) fn window(
        &self,
        start: usize,
        len: usize,
    ) -> impl ExactSizeIterator<Item = usize> + '_ {
        (start..start + len).map(|pos| self[pos])
    }
}

impl std::ops::Index<usize> for TraversalAxis {
    type Output = usize;
    fn index(&self, pos: usize) -> &usize {
        let tail = self.len() - self.origin;
        &self.keys[if pos < tail {
            self.origin + pos
        } else {
            pos - tail
        }]
    }
}

// Count occupied (value, sequence) pairs, not rows. Multiple members at a
// coordinate therefore cost one entry, and unsequenced values never enter.
#[derive(Default)]
pub(super) struct SequenceAxes {
    values: BTreeMap<usize, usize>,
    sequences: BTreeMap<usize, usize>,
    scratch: AssignedValueSequenceIndex,
    #[cfg(test)]
    pub(super) updates: usize,
}

impl SequenceAxes {
    pub(super) fn insert(&mut self, value: usize, sequence: usize) {
        self.scratch.values.insert(&mut self.values, value);
        self.scratch
            .sequence_keys
            .insert(&mut self.sequences, sequence);
        #[cfg(test)]
        {
            self.updates += 1;
        }
    }

    pub(super) fn remove(&mut self, value: usize, sequence: usize) {
        self.scratch.values.remove(&mut self.values, value);
        self.scratch
            .sequence_keys
            .remove(&mut self.sequences, sequence);
        #[cfg(test)]
        {
            self.updates += 1;
        }
    }
}

impl ScalarAssignmentState {
    pub(super) fn finish_step(&mut self, index: Option<AssignedValueSequenceIndex>) {
        if let Some(order) = &mut self.positions {
            order.ready = false;
        }
        if let (Some(axes), Some(index)) = (&mut self.axes, index) {
            axes.scratch = index;
        }
    }
}

#[cfg(test)]
pub(super) fn assigned_value_sequence_index(
    state: &ScalarAssignmentState,
    options: ScalarAssignmentMoveOptions,
) -> AssignedValueSequenceIndex {
    let mut axes = SequenceAxes::default();
    for &(value, key) in state.sequence_entries() {
        axes.insert(value, key);
    }
    axes.rotate(options, state.sequence_target, &mut || false)
        .unwrap()
}

impl SequenceAxes {
    fn rotate(
        &mut self,
        options: ScalarAssignmentMoveOptions,
        target: Option<usize>,
        stop: &mut impl FnMut() -> bool,
    ) -> Option<AssignedValueSequenceIndex> {
        self.scratch
            .values
            .prepare(&self.values, options.entity_offset, stop)?;
        self.scratch
            .sequence_keys
            .prepare(&self.sequences, options.entity_offset, stop)?;
        if stop() {
            return None;
        }
        self.scratch.target = target;
        Some(std::mem::take(&mut self.scratch))
    }
}

impl AssignedValueSequenceIndex {
    pub(super) fn build(
        state: &mut ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<Self> {
        use crate::phase::control::GENERATION_POLL_INTERVAL;
        if state.axes.is_none() {
            let mut axes = Box::<SequenceAxes>::default();
            {
                let mut rows = state.sequence_entries();
                while rows.len() != 0 {
                    if should_stop() || work.stopped() {
                        return None;
                    }
                    let count = rows.len().min(GENERATION_POLL_INTERVAL);
                    for &(value, key) in rows.by_ref().take(count) {
                        axes.insert(value, key);
                    }
                    if let Some(cost) = work.meter() {
                        cost.index_rows += count as u128;
                    }
                }
            }
            state.axes = Some(axes);
        } else {
            if should_stop() || work.stopped() {
                return None;
            }
            // Family learning charges logical indexed coordinates. Pool reuse
            // must not change the scheduler's cost or seeded traversal order.
            if let Some(cost) = work.meter() {
                cost.index_rows += state.sequence_entries().len() as u128;
            }
        }
        state
            .axes
            .as_mut()?
            .rotate(options, state.sequence_target, &mut || {
                should_stop() || work.stopped()
            })
    }
}
