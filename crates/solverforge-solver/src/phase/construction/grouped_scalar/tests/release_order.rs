use super::super::assignment_value_index::assigned_value_sequence_index;
use super::{ScalarAssignmentMoveOptions, ScalarAssignmentState, ValueRunGapSwapCursor};
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};

#[test]
fn interrupted_release_order_reloads_both_lists_for_the_same_pair() {
    type Plan = Vec<Option<usize>>;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        Plan::len,
        "value",
        |plan, row, _| plan[row],
        |plan, row, _, value| plan[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let group = ScalarGroup::assignment("runs", ScalarTarget::from_descriptor_index(0, "value"))
        .with_sequence_key(|_: &Plan, row, _| Some(if row < 4 { row } else { 2 * row - 3 }));
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![group], &[slot]).remove(0).kind
    else {
        panic!("expected assignment binding");
    };
    let mut plan = vec![Some(0); 4 + 8 * GENERATION_POLL_INTERVAL];
    plan[1] = Some(1);
    let state = ScalarAssignmentState::new(&binding, &plan);
    let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let index = assigned_value_sequence_index(&state, options);
    let mut cursor = ValueRunGapSwapCursor::new(options, &index);
    let mut polls = 0;
    let stopped = cursor.ensure_pair_loaded(&index, &state, &mut || {
        polls += 1;
        polls == index.sequence_keys.len() + 2
    });
    assert_eq!(stopped, None);
    assert!(cursor.fill_sequences.is_empty());
    assert!(cursor.release_sequences.is_empty());
    assert_eq!(cursor.pairs.current(&index.values), Some((0, 1)));

    cursor
        .ensure_pair_loaded(&index, &state, &mut || false)
        .unwrap();
    assert_eq!(cursor.fill_sequences, [1]);
    let islands = std::iter::once(0).chain((4..plan.len()).map(|row| 2 * row - 3));
    assert!(cursor
        .release_sequences
        .into_iter()
        .eq(islands.chain([2, 3])));
}
