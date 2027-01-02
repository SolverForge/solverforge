use super::super::assignment_value_index::assigned_value_sequence_index;
use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL as N;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;
use std::cell::Cell;

#[derive(Clone)]
struct Plan;

impl PlanningSolution for Plan {
    type Score = SoftScore;
    fn score(&self) -> Option<SoftScore> {
        None
    }
    fn set_score(&mut self, _: Option<SoftScore>) {}
}

thread_local! {
    static TAIL_READS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn promoted_terminal_bucket_is_checked_but_not_rebuilt_on_retry() {
    // Keys 0,1,2,3 hold values 0,1,1,0. Key 2 alone spans a poll chunk.
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |_: &Plan| N + 3,
        "value",
        |_, row, _| Some(usize::from((1..=N + 1).contains(&row))),
        |_, _, _, _| panic!("discovery must not mutate"),
        ValueSource::EntitySlice {
            values_for_entity: |_, row, _| {
                if (2..=N + 1).contains(&row) {
                    TAIL_READS.set(TAIL_READS.get() + 1);
                }
                &[0, 1]
            },
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("cut", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|_: &Plan, row, _| Some(if row == N + 2 { 3 } else { row.min(2) }));
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    let mut options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    options.max_rematch_size = 2;
    let mut state = ScalarAssignmentState::new(&group, &Plan);
    let index = assigned_value_sequence_index(&state, options);
    let mut cursor = IntervalCursor::new(options, &index, 1);
    let promoted = cursor
        .next(&index, &group, &Plan, &mut state, &mut || false)
        .unwrap();
    assert_eq!(promoted.prefix_ends(), Some(&[N + 1][..]));
    assert_eq!(cursor.edits_built, N + 1);
    let mut polls = 0;
    TAIL_READS.set(0);
    assert!(cursor
        .next(&index, &group, &Plan, &mut state, &mut || {
            polls += 1;
            polls == 3
        })
        .is_none());
    assert_eq!(TAIL_READS.get(), N - 2);
    let before = cursor.edits_built;
    TAIL_READS.set(0);
    let ordinary = cursor
        .next(&index, &group, &Plan, &mut state, &mut || false)
        .unwrap();
    assert_eq!(TAIL_READS.get(), N);
    assert_eq!(cursor.edits_built - before, 1);
    assert_eq!(ordinary.prefix_ends(), Some(&[1][..]));
    assert_eq!(ordinary.edits()[0].entity_index, 1);
    assert_eq!(ordinary.edits()[0].to_value, Some(0));
}
