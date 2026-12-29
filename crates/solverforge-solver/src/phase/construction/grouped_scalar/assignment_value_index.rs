use super::assignment_candidate::{order_candidates, ScalarAssignmentMoveOptions};
use super::assignment_state::ScalarAssignmentState;
use std::collections::BTreeMap;

/// Rotated traversal coordinates. Membership lives only in the committed base.
#[derive(Default)]
pub(super) struct AssignedValueSequenceIndex {
    pub(super) values: Vec<usize>,
    pub(super) target: Option<usize>,
    pub(super) sequence_keys: Vec<usize>,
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
        *self.values.entry(value).or_default() += 1;
        *self.sequences.entry(sequence).or_default() += 1;
        #[cfg(test)]
        {
            self.updates += 1;
        }
    }

    pub(super) fn remove(&mut self, value: usize, sequence: usize) {
        for (axis, key) in [(&mut self.values, value), (&mut self.sequences, sequence)] {
            let count = axis.get_mut(&key).expect("occupied coordinate");
            *count -= 1;
            if *count == 0 {
                axis.remove(&key);
            }
        }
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
        use crate::phase::control::GENERATION_POLL_INTERVAL;
        for (axis, out) in [
            (&self.values, &mut self.scratch.values),
            (&self.sequences, &mut self.scratch.sequence_keys),
        ] {
            out.clear();
            let mut keys = axis.keys().copied();
            while keys.len() != 0 {
                if stop() {
                    return None;
                }
                out.extend(keys.by_ref().take(GENERATION_POLL_INTERVAL));
            }
            order_candidates(out, options);
        }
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
