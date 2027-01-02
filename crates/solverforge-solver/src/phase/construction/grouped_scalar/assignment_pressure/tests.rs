use super::take_pressure_rows;

#[test]
fn mixed_pressure_orders_reuse_both_buffers_in_either_opening_order() {
    let optional = Vec::with_capacity(8);
    let all = Vec::with_capacity(128);
    let small = optional.as_ptr();
    let large = all.as_ptr();
    let mut pool = vec![optional, all];

    assert_eq!(take_pressure_rows(&mut pool, 0).capacity(), 0);
    let short = take_pressure_rows(&mut pool, 8);
    let long = take_pressure_rows(&mut pool, 128);
    assert_eq!(short.as_ptr(), small);
    assert_eq!(long.as_ptr(), large);

    pool.extend([long, short]);
    let long = take_pressure_rows(&mut pool, 128);
    let short = take_pressure_rows(&mut pool, 8);
    assert_eq!(long.as_ptr(), large);
    assert_eq!(short.as_ptr(), small);
}

#[derive(Clone, Debug)]
struct Plan([Option<usize>; 4]);

impl solverforge_core::domain::PlanningSolution for Plan {
    type Score = solverforge_core::score::SoftScore;

    fn score(&self) -> Option<Self::Score> {
        None
    }

    fn set_score(&mut self, _: Option<Self::Score>) {}

    const HAS_PINNED_ENTITIES: bool = true;

    fn is_entity_pinned(&self, descriptor: usize, row: usize) -> bool {
        descriptor == 0 && row == 0
    }
}

#[test]
fn guided_pressure_rotates_movable_ties_and_reprices_after_a_blocker_commit() {
    use super::ScalarAssignmentState;
    use crate::builder::context::scalar::group::bind_scalar_groups;
    use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
    use crate::phase::construction::grouped_scalar::{
        assignment_family::AssignmentFamilyCursor, ScalarAssignmentMoveOptions,
    };
    use crate::planning::scalar::target::ScalarTarget;
    use crate::planning::{ScalarGroup, ScalarGroupLimits};

    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |p: &Plan| p.0.len(),
        "value",
        |p, row, _| p.0[row],
        |p, row, _, value| p.0[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, row, _| match row {
                0 => &[0, 5],
                1 => &[1, 4, 5],
                2 => &[2, 4, 5],
                _ => &[3, 6],
            },
        },
        true,
    );
    let group =
        ScalarGroup::assignment("pressure", ScalarTarget::from_descriptor_index(0, "value"))
            .with_capacity_key(|_: &Plan, row, value| match (row, value) {
                (1, 5) | (3, 6) => Some(99),
                _ => None,
            });
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![group], &[slot]).remove(0).kind
    else {
        panic!()
    };
    let mut plan = Plan([0, 1, 2, 3].map(Some));
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let opts = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 1);
    // Static rotation includes every row. Guided offset one selects the second movable row.
    for (guided, expected_row, expected_value) in [(false, 1, 4), (true, 2, 4), (true, 2, 5)] {
        if expected_value == 5 {
            plan.0[3] = Some(6);
            state.refresh_rows(&binding, &plan, [(3, plan.0[3])], false);
        }
        state.guide_penalties = guided;
        let AssignmentFamilyCursor::EntityValues(mut cursor) =
            AssignmentFamilyCursor::reassignment(
                &binding,
                &plan,
                &mut state,
                opts,
                &mut (),
                &mut || false,
            )
            .unwrap()
        else {
            panic!()
        };
        let candidate = cursor
            .next(&binding, &plan, &mut state, &mut vec![], &mut || false)
            .unwrap();
        let [edit] = candidate.edits() else { panic!() };
        assert_eq!(
            (edit.entity_index, edit.to_value),
            (expected_row, Some(expected_value))
        );
    }
}
