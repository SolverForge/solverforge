use super::*;
use crate::builder::{
    ScalarAssignmentBinding, ScalarGroupBindingKind, ScalarVariableSlot, ValueSource,
};
use crate::phase::construction::grouped_scalar::assignment_value_interval::IntervalCursor;
use crate::planning::ScalarGroup;

const BASE: [Option<usize>; 6] = [Some(0), Some(0), Some(2), Some(2), Some(0), Some(0)];

fn fixture() -> (ValuePlan, ScalarAssignmentBinding<ValuePlan>) {
    let plan = ValuePlan {
        assignments: BASE.into(),
        sequences: (0..6).collect(),
        score: None,
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "ValueRow",
        |s: &ValuePlan| s.assignments.len(),
        "value",
        |s, e, _| s.assignments[e],
        |_, _, _, _| panic!("generation must not write"),
        ValueSource::EntitySlice {
            values_for_entity: |_, e, _| if e == 4 { &[0, 1, 2] } else { &[0, 2] },
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("exchange", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_: &ValuePlan, _| true)
            .with_sequence_key(|s, e, _| Some(s.sequences[e]))
            .with_capacity_key(|s, e, v| Some(3 * s.sequences[e] + v))
            .with_assignment_rule(|s, left, x, right, y| {
                assert_eq!(s.assignments, BASE);
                (left, x, right, y) != (3, 0, 4, 0)
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    (plan, group)
}

#[test]
fn residual_rematch_keeps_the_allowed_anchor_on_the_opposite_boundary() {
    use crate::phase::construction::grouped_scalar::assignment_path::repair_window;

    let (mut plan, group) = fixture();
    plan.sequences[1] = 3;
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut opts = options(0);
    opts.max_depth = 2;
    opts.max_rematch_size = 4;
    opts.value_candidate_limit = None;
    // Row 1 displaces 3 into its vacated slot. At value 0 the new edge
    // 2 -> 3 is legal, but 3 -> 4 forces the last rematch.
    let mut edits = vec![
        group.target().compound_edit(1, Some(2)),
        group.target().compound_edit(2, Some(0)),
    ];
    assert_eq!(
        repair_window(&group, &plan, &mut state, opts, &mut edits, &mut || false),
        Some(true)
    );
    let mut rows = BASE;
    for edit in edits {
        rows[edit.entity_index] = edit.to_value;
    }
    assert_eq!(rows, [Some(0), Some(2), Some(0), Some(0), Some(1), Some(0)]);
}

#[test]
fn failed_cut_repairs_only_the_blocker_and_preserves_every_ordinary_end() {
    let (plan, group) = fixture();
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    let mut drain = |rank, guided, limit, cancel| {
        state.guide_penalties = guided;
        let mut opts = options(0);
        opts.max_rematch_size = limit;
        opts.value_candidate_limit = None;
        let index = assigned_value_sequence_index(&state, opts);
        let mut cursor = IntervalCursor::new(opts, &index, rank);
        let mut proposals = Vec::new();
        let mut polls = 0;
        loop {
            let mut interrupted = false;
            let trial = cursor.next(&index, &group, &plan, &mut state, &mut || {
                polls += 1;
                interrupted |= polls == cancel;
                polls == cancel
            });
            assert_eq!(before, state.index_snapshot());
            if interrupted {
                assert!(trial.is_none());
                assert_eq!(polls, cancel);
                continue;
            }
            let Some(trial) = trial else { break };
            let mut ends = Vec::new();
            for &end in trial.prefix_ends().unwrap() {
                let mut rows = BASE;
                for edit in &trial.edits()[..end] {
                    assert_eq!(rows[edit.entity_index], BASE[edit.entity_index]);
                    rows[edit.entity_index] = edit.to_value;
                }
                ends.push(rows);
            }
            proposals.push(ends);
        }
        (proposals, polls)
    };
    for rotation in [0, 1] {
        assert_eq!(
            drain(rotation, true, 2, 0).0,
            drain(rotation, false, 2, 0).0
        );
    }
    assert_eq!(drain(0, true, 4, 0).0, drain(0, false, 4, 0).0);
    for limit in [3, 4] {
        let (baseline, polls) = drain(1, true, limit, 0);
        assert_eq!(baseline[0], [[0, 0, 0, 0, 1, 0].map(Some)]);
        let ordinary = drain(1, false, limit, 0).0;
        // A three-edit repair must not suppress the three-edit swap.
        assert!(ordinary
            .iter()
            .any(|ends| ends
                .starts_with(&[[0, 0, 0, 2, 0, 0].map(Some), [0, 0, 0, 0, 2, 0].map(Some),])));
        let mut expected = ordinary.into_iter().flatten().collect::<Vec<_>>();
        let mut actual = baseline[1..].iter().flatten().copied().collect::<Vec<_>>();
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual, expected);
        for cancel in 1..=polls {
            assert_eq!(drain(1, true, limit, cancel).0, baseline, "poll {cancel}");
        }
    }
}

#[test]
fn static_swaps_follow_rotated_starts_then_lengths_across_sparse_keys() {
    use crate::phase::construction::grouped_scalar::assignment_block::{
        ValueLongWindowCursor, ValueWindowCursor,
    };
    let group = binding();
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(0), Some(1), Some(0)],
        sequences: vec![0, 1, 4, 8, 9],
        score: None,
    };
    for offset in [0, 1, 2, 4, usize::MAX] {
        let mut opts = options(offset);
        opts.max_depth = 3;
        opts.max_rematch_size = 4;
        let mut state = ScalarAssignmentState::new(&group, &plan);
        let index = assigned_value_sequence_index(&state, opts);
        let mut short = ValueWindowCursor::new(opts, &index);
        let mut long = ValueLongWindowCursor::new(opts, &index);
        let mut rows: Vec<_> = (0..5).collect();
        order_candidates(&mut rows, opts);
        for fixed in [false, true] {
            let mut next = || {
                if fixed {
                    long.next(&index, &group, &plan, &mut state, &mut || false)
                } else {
                    short.next(&index, &group, &plan, &mut state, &mut || false)
                }
            };
            for start in 0..rows.len() {
                let lengths = if fixed { 4..=4 } else { 2..=3 };
                for len in lengths {
                    let Some(window) = rows.get(start..start + len) else {
                        break;
                    };
                    let candidate = next().unwrap();
                    assert_eq!(candidate.edits().len(), len);
                    for (edit, &row) in candidate.edits().iter().zip(window) {
                        assert_eq!(edit.entity_index, row);
                        assert_eq!(edit.to_value, Some(1 - row % 2));
                    }
                }
            }
            assert!(next().is_none());
        }
    }
}
