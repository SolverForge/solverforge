use super::*;
use crate::phase::construction::grouped_scalar::assignment_stream::ScalarAssignmentMoveCursor;
use solverforge_scoring::SequenceMember;

fn roster() -> crate::builder::ScalarAssignmentBinding<ValuePlan> {
    roster_with_capacity(|s, e, v| Some(s.sequences[e] * 3 + v))
}

fn roster_with_capacity(
    capacity: fn(&ValuePlan, usize, usize) -> Option<usize>,
) -> crate::builder::ScalarAssignmentBinding<ValuePlan> {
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
    let declaration =
        ScalarGroup::assignment("roster", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_: &ValuePlan, _| true)
            .with_capacity_key(capacity)
            .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e]))
            .with_assignment_rule(|s: &ValuePlan, a, x, b, y| {
                !(s.score.is_some() && x == 2 && y == 2 && (a, b) == (2, 3))
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    group
}

fn fragmented() -> ValuePlan {
    ValuePlan {
        assignments: vec![Some(2), Some(0), Some(0), Some(1), Some(2)],
        sequences: vec![0, 1, 2, 3, 4],
        score: None,
    }
}

fn targeted(
    group: &crate::builder::ScalarAssignmentBinding<ValuePlan>,
    plan: &ValuePlan,
) -> ScalarAssignmentState {
    let mut state = ScalarAssignmentState::new(group, plan);
    state.guide_penalties = true;
    state.target_sequence(&mut [0, 4].map(|row| SequenceMember {
        group_start: 0,
        row,
        point: plan.sequences[row] as i64,
    }));
    assert_eq!(state.sequence_target, Some(2));
    state
}

#[test]
fn bridge_exchanges_donor_capacity_before_repairing_residuals() {
    let group = roster_with_capacity(|_, row, value| {
        // Each donor needs the other's slot. Row 5, when present, is
        // outside the bridge and must move to free the remaining slot.
        Some(match (row, value) {
            (1, 2) => 3 * 3 + 1,
            (3, 2) => 3,
            (2, 2) => 5 * 3,
            // Row 5 needs row 6's slot. Row 6 must skip the occupied
            // endpoint at row 0 before it can finish the augmenting path.
            (5, 1) => 6 * 3,
            (5, 2) | (6, 1) => 2,
            _ => row * 3 + value,
        })
    });
    for residuals in 0..=2 {
        let mut plan = fragmented();
        for i in 0..residuals {
            plan.assignments.push(Some(0));
            plan.sequences.push(6 + i);
        }
        let mut state = targeted(&group, &plan);
        let before = state.index_snapshot();
        let anchors = [(1, Some(2)), (2, Some(2)), (3, Some(2))];
        for donor in [&anchors[..2], &anchors[2..]] {
            assert!(!state.assignment_feasible_after_edits(&group, &plan, donor));
        }
        assert_eq!(
            state.assignment_feasible_after_edits(&group, &plan, &anchors),
            residuals == 0
        );
        let mut opts = options(0);
        opts.value_candidate_limit = None;
        opts.max_depth = 2;
        opts.max_rematch_size = anchors.len() + residuals;
        let index = assigned_value_sequence_index(&state, opts);
        let mut polls = 0;
        let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
        let candidate = cursor
            .next(&index, &group, &plan, &mut state, &mut || {
                polls += 1;
                false
            })
            .unwrap();
        let mut expected = vec![Some(2); 5];
        expected.extend((1..=residuals).map(Some));
        let check = |candidate: crate::heuristic::r#move::CompoundScalarMove<'_, ValuePlan>| {
            let edits = candidate.edits();
            assert_eq!(edits.len(), opts.max_rematch_size);
            for (row, &value) in expected.iter().enumerate() {
                let actual = edits
                    .iter()
                    .find(|edit| edit.entity_index == row)
                    .map_or(plan.assignments[row], |edit| edit.to_value);
                assert_eq!(actual, value, "row {row}");
            }
        };
        check(candidate);
        for limit in 1..=polls {
            let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
            let mut calls = 0;
            assert!(cursor
                .next(&index, &group, &plan, &mut state, &mut || {
                    calls += 1;
                    calls == limit
                })
                .is_none());
            assert_eq!(calls, limit);
            assert_eq!(state.index_snapshot(), before);
            check(
                cursor
                    .next(&index, &group, &plan, &mut state, &mut || false)
                    .unwrap(),
            );
        }
        assert_eq!(state.index_snapshot(), before);
    }
}

#[test]
fn run_bridge_reaches_the_full_assignment_stream() {
    let group = roster();
    let plan = fragmented();
    for guided in [false, true] {
        let state = if guided {
            targeted(&group, &plan)
        } else {
            ScalarAssignmentState::new(&group, &plan)
        };
        let before = state.index_snapshot();
        let opts = ScalarAssignmentMoveOptions::for_selector(
            ScalarGroupLimits::new(),
            None,
            usize::MAX,
            2,
        );
        let mut stream = ScalarAssignmentMoveCursor::with_pooled_state(opts, state);
        let mut count = 0;
        while let Some(candidate) = stream.next_move_with_control(&group, &plan, &mut || false) {
            let mut result = plan.assignments.clone();
            for edit in candidate.edits() {
                result[edit.entity_index] = edit.to_value;
            }
            if result == [Some(2); 5] {
                count += 1;
            }
        }
        assert_eq!(stream.into_state().index_snapshot(), before);
        assert_eq!(count, usize::from(guided));
    }
}
#[test]
fn bridge_uses_rotating_support_without_attribution_and_retries_after_stop() {
    let group = roster();
    let plan = fragmented();
    let mut state = ScalarAssignmentState::new(&group, &plan);
    state.guide_penalties = true;
    let before = state.index_snapshot();
    let mut opts = options(2);
    opts.value_candidate_limit = None;
    let index = assigned_value_sequence_index(&state, opts);
    let mut polls = 0;
    for limit in [usize::MAX, 1, 7] {
        let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
        let mut calls = 0;
        let mut candidate = cursor.next(&index, &group, &plan, &mut state, &mut || {
            calls += 1;
            calls > limit
        });
        if limit != usize::MAX {
            assert!(polls > limit);
            assert!(candidate.is_none());
            candidate = cursor.next(&index, &group, &plan, &mut state, &mut || false);
        } else {
            polls = calls;
        }
        let candidate = candidate.unwrap();
        assert_eq!(
            candidate
                .edits()
                .iter()
                .map(|e| (e.entity_index, e.to_value))
                .collect::<Vec<_>>(),
            [(1, Some(2)), (2, Some(2)), (3, Some(2))]
        );
        assert_eq!(before, state.index_snapshot());
    }
}

#[test]
fn bridge_respects_support_edit_limit_edges_and_whole_runs() {
    let group = roster();
    for case in ["support", "limit", "edge", "split", "missing", "valid"] {
        let mut plan = fragmented();
        let mut opts = options(0);
        opts.value_candidate_limit = None;
        match case {
            "support" => opts.value_candidate_limit = Some(2),
            "limit" => opts.max_rematch_size = 2,
            "edge" => plan.score = Some(Default::default()),
            "split" => {
                plan.sequences.push(0);
                plan.assignments.push(Some(0));
            }
            "missing" => plan.sequences[4] = 5,
            _ => (),
        }
        let mut state = targeted(&group, &plan);
        let before = state.index_snapshot();
        let index = assigned_value_sequence_index(&state, opts);
        let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
        let mut found = false;
        while let Some(candidate) = cursor.next(&index, &group, &plan, &mut state, &mut || false) {
            let mut result = plan.assignments.clone();
            for e in candidate.edits() {
                result[e.entity_index] = e.to_value;
            }
            found |= result[..5] == [Some(2); 5];
        }
        assert_eq!(found, case == "valid", "{case}");
        assert_eq!(state.index_snapshot(), before);
    }
}
