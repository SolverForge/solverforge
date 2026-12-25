use super::assignment_candidate::{order_candidates, ScalarAssignmentMoveOptions};
use super::assignment_state::ScalarAssignmentState;
use solverforge_core::fast_hash::FastSet;

/// Rotated traversal coordinates. Membership lives only in the committed base.
pub(super) struct AssignedValueSequenceIndex {
    pub(super) values: Vec<usize>,
    pub(super) target: Option<usize>,
    pub(super) sequence_keys: Vec<usize>,
}

pub(super) fn assigned_value_sequence_index(
    state: &ScalarAssignmentState,
    options: ScalarAssignmentMoveOptions,
) -> AssignedValueSequenceIndex {
    let mut assigned_values = FastSet::default();
    let mut sequence_keys = FastSet::default();
    for &(value, key) in state.sequence_entries() {
        assigned_values.insert(value);
        sequence_keys.insert(key);
    }
    let mut values = assigned_values.into_iter().collect::<Vec<_>>();
    values.sort_unstable();
    order_candidates(&mut values, options);

    let mut sequence_keys = sequence_keys.into_iter().collect::<Vec<_>>();
    sequence_keys.sort_unstable();
    order_candidates(&mut sequence_keys, options);

    AssignedValueSequenceIndex {
        target: state.sequence_target,
        values,
        sequence_keys,
    }
}
