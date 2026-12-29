use super::*;
use crate::phase::construction::grouped_scalar::{
    assignment_state::ScalarAssignmentState, assignment_value_cycle::ValueWindowCycleCursor,
    assignment_value_index::assigned_value_sequence_index,
};

fn roster() -> crate::builder::ScalarAssignmentBinding<ValuePlan> {
    use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
    use crate::planning::ScalarGroup;
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "ValueRow",
        |s: &ValuePlan| s.assignments.len(),
        "value",
        |s, e, _| s.assignments[e],
        |s, e, _, v| s.assignments[e] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("roster", ScalarTarget::from_descriptor_index(0, "value"))
                .with_required_entity(|_: &ValuePlan, _| true)
                .with_capacity_key(|s: &ValuePlan, e, v| {
                    Some(s.sequences[e].wrapping_mul(3).wrapping_add(v))
                })
                .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e]))
                .with_assignment_rule(|s: &ValuePlan, a, x, b, y| {
                    !(s.score.is_some() && x == 1 && y == 1 && a.min(b) == 0 && a.max(b) == 3)
                }),
        ],
        &[slot],
    );
    match groups.remove(0).kind {
        ScalarGroupBindingKind::Assignment(binding) => binding,
        _ => panic!("expected assignment binding"),
    }
}

fn cycles(plan: &ValuePlan, limit: usize, guided: bool) -> Vec<Vec<usize>> {
    let group = roster();
    let mut state = ScalarAssignmentState::new(&group, plan);
    state.guide_penalties = guided;
    let before = state.index_snapshot();
    let mut opts = options(0);
    opts.max_depth = 3;
    opts.max_rematch_size = limit;
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = ValueWindowCycleCursor::new(opts, &index);
    let mut results = Vec::new();
    while let Some(m) = cursor.next(&index, &group, plan, &mut state, &mut || false) {
        let mut result: Vec<_> = plan.assignments.iter().map(|v| v.unwrap()).collect();
        for edit in m.edits() {
            result[edit.entity_index] = edit.to_value.unwrap();
        }
        results.push(result);
        assert_eq!(before, state.index_snapshot());
    }
    results
}

#[test]
fn occupied_cycle_exchanges_different_pairs_without_moving_off_days() {
    let mut plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(1), Some(2)],
        sequences: vec![0, 0, 1, 1],
        score: None,
    };
    let ordinary = cycles(&plan, 4, false);
    assert_eq!(ordinary, [[1, 2, 2, 0], [2, 0, 0, 1]]);
    let guided = cycles(&plan, 4, true);
    assert_eq!(guided[0], [1, 0, 2, 1]);
    assert_eq!(guided[1..], ordinary);
    assert_eq!(cycles(&plan, 3, true), ordinary);
    plan.score = Some(Default::default());
    assert_eq!(cycles(&plan, 4, true), ordinary);
    plan.score = None;
    plan.sequences = vec![usize::MAX - 1, usize::MAX - 1, usize::MAX, usize::MAX];
    assert_eq!(cycles(&plan, 4, true), cycles(&plan, 4, false));
    plan.sequences = vec![0, 0, 3, 3];
    assert_eq!(cycles(&plan, 4, true), ordinary);
}

#[test]
fn occupied_cycle_preserves_lone_middle_assignment_and_both_orientations() {
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(2), Some(1), Some(0), Some(2)],
        sequences: vec![0, 0, 0, 1, 2, 2],
        score: None,
    };
    let mut guided = cycles(&plan, 5, true);
    for expected in [[1, 2, 0, 1, 2, 0], [2, 0, 1, 1, 2, 0]] {
        let pos = guided.iter().position(|v| *v == expected).unwrap();
        guided.remove(pos);
    }
    assert_eq!(guided, cycles(&plan, 5, false));
}
