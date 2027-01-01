use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use solverforge_core::score::SoftScore;
use std::cell::Cell;

#[derive(Clone)]
struct Plan {
    values: [Option<usize>; 4],
    score: Option<SoftScore>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<SoftScore> {
        self.score
    }

    fn set_score(&mut self, score: Option<SoftScore>) {
        self.score = score;
    }
}

thread_local! {
    static READS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn rematch_recounts_untouched_domains_only_on_controlled_pull() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| plan.values[row],
        |plan, row, _, value| plan.values[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2, 3],
        },
        true,
    )
    .with_candidate_values(|plan, row, _| {
        READS.set(READS.get() + 1);
        match (row, plan.values[1]) {
            (0, _) => &[0, 3],
            (1, None) => &[0],
            (1, Some(_)) => panic!("retired domain read"),
            (2, None) => &[0, 0],
            (2, Some(_)) => &[1, 2],
            (3, None) => &[0, 0, 0],
            (3, Some(_)) => &[1, 1, 1],
            _ => unreachable!(),
        }
    });
    let spec = ScalarGroup::assignment(
        "assignment",
        ScalarTarget::from_descriptor_index(0, "value"),
    )
    .with_required_entity(|_: &Plan, _| true)
    .with_capacity_key(|_, _, value| Some(value));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!("expected assignment");
    };
    let mut plan = Plan {
        values: [Some(0), None, None, None],
        score: None,
    };
    let options = ScalarAssignmentMoveOptions::for_construction(ScalarGroupLimits::new());
    let mut cursor = ScalarAssignmentMoveCursor::required(&group, &plan, options, Vec::new());
    let first = cursor
        .next_move_with_control(&group, &plan, &mut || false)
        .unwrap();
    for edit in first.edits() {
        plan.values[edit.entity_index] = edit.to_value;
    }
    assert_eq!(plan.values, [Some(3), Some(0), None, None]);
    READS.set(0);
    assert!(cursor.resume_after_placement(
        &group,
        &plan,
        &[0, 1],
        1,
        &mut ResumeScratch::default()
    ));
    assert_eq!(READS.get(), 0);
    assert!(cursor
        .next_move_with_control(&group, &plan, &mut || READS.get() != 0)
        .is_none());
    assert_eq!(READS.get(), 1);
    // Opening degrees knew only 0. Counting just row 2 would also break
    // the tie in favor of 1, but row 3 now needs that value.
    let next = cursor
        .next_move_with_control(&group, &plan, &mut || false)
        .unwrap();
    assert_eq!(next.edits().len(), 1);
    assert_eq!(next.edits()[0].entity_index, 2);
    assert_eq!(next.edits()[0].to_value, Some(2));
}
