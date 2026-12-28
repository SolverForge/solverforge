use super::assignment_candidate::{order_candidates, ScalarAssignmentMoveOptions};
use super::assignment_state::ScalarAssignmentState;
use solverforge_core::fast_hash::FastSet;

/// Rotated traversal coordinates. Membership lives only in the committed base.
pub(super) struct AssignedValueSequenceIndex {
    pub(super) values: Vec<usize>,
    pub(super) target: Option<usize>,
    pub(super) sequence_keys: Vec<usize>,
}

#[cfg(test)]
pub(super) fn assigned_value_sequence_index(
    state: &ScalarAssignmentState,
    options: ScalarAssignmentMoveOptions,
) -> AssignedValueSequenceIndex {
    AssignedValueSequenceIndex::build(state, options, &mut || false, &mut ()).unwrap()
}

impl AssignedValueSequenceIndex {
    pub(super) fn build(
        state: &ScalarAssignmentState,
        options: ScalarAssignmentMoveOptions,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<Self> {
        use crate::phase::control::GENERATION_POLL_INTERVAL;
        let mut assigned_values = FastSet::default();
        let mut sequence_keys = FastSet::default();
        let mut rows = state.sequence_entries();
        while rows.len() > 0 {
            if should_stop() || work.stopped() {
                return None;
            }
            let count = rows.len().min(GENERATION_POLL_INTERVAL);
            for &(value, key) in rows.by_ref().take(count) {
                assigned_values.insert(value);
                sequence_keys.insert(key);
            }
            if let Some(w) = work.ledger() {
                w.meter.index_rows += count as u128;
            }
        }
        if should_stop() || work.stopped() {
            return None;
        }
        let mut values = assigned_values.into_iter().collect::<Vec<_>>();
        values.sort_unstable();
        order_candidates(&mut values, options);

        if should_stop() || work.stopped() {
            return None;
        }
        let mut sequence_keys = sequence_keys.into_iter().collect::<Vec<_>>();
        sequence_keys.sort_unstable();
        order_candidates(&mut sequence_keys, options);

        if should_stop() || work.stopped() {
            return None;
        }
        Some(Self {
            target: state.sequence_target,
            values,
            sequence_keys,
        })
    }
}
