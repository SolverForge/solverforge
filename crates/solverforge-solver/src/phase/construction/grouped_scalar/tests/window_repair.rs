use super::*;

#[path = "window_repair/interval.rs"]
mod interval;
#[path = "run_bridge.rs"]
mod run_bridge;
use crate::phase::construction::grouped_scalar::{
    assignment_block::ValueBlockReassignmentCursor, assignment_state::ScalarAssignmentState,
    assignment_value_index::assigned_value_sequence_index,
};
fn constrained() -> crate::builder::ScalarAssignmentBinding<ValuePlan> {
    fixture(false)
}
fn fixture(exchange: bool) -> crate::builder::ScalarAssignmentBinding<ValuePlan> {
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
            values_for_entity: if exchange {
                |_, _, _| &[0, 1]
            } else {
                |_, e, _| if e < 2 { &[0, 1] } else { &[1, 2] }
            },
        },
        true,
    );
    let mut groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment("values", ScalarTarget::from_descriptor_index(0, "value"))
                .with_required_entity(|_: &ValuePlan, _| true)
                .with_capacity_key(|s: &ValuePlan, e, v| Some(s.sequences[e] * 3 + v))
                .with_assignment_rule(|s: &ValuePlan, left, a, right, b| {
                    assert_eq!(s.assignments, [Some(0), Some(0), Some(1), Some(1)]);
                    !(s.score.is_some() && (left, a, right, b) == (2, 2, 3, 2))
                })
                .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e])),
        ],
        &[slot],
    );
    match groups.remove(0).kind {
        ScalarGroupBindingKind::Assignment(binding) => binding,
        _ => panic!("expected assignment binding"),
    }
}

fn initial() -> ValuePlan {
    ValuePlan {
        assignments: vec![Some(0), Some(0), Some(1), Some(1)],
        sequences: vec![0, 1, 0, 1],
        score: None,
    }
}
#[test]
fn required_slot_never_lost() {
    let b = constrained();
    let p = initial();
    let mut state = ScalarAssignmentState::new(&b, &p);
    let mut opts = options(0);
    opts.value_candidate_limit = None;
    let index = assigned_value_sequence_index(&state, opts);
    assert_eq!(index.values.len(), 2);
    for row in 0..2 {
        assert!(!state.assignment_feasible_after_edits(&b, &p, &[(row, Some(1))]));
    }
    assert!(!state.assignment_feasible_after_edits(&b, &p, &[(2, None)]));
    for (guided, limit, found) in [(false, 4, false), (true, 3, false), (true, 4, true)] {
        state.guide_penalties = guided;
        opts.max_rematch_size = limit;
        let mut block = ValueBlockReassignmentCursor::new(opts, &index);
        let candidate = block.next(&index, &b, &p, &mut state, &mut || false);
        assert_eq!(candidate.is_some(), found);
        if let Some(m) = candidate {
            let mut result = p.assignments.clone();
            for edit in m.edits() {
                result[edit.entity_index] = edit.to_value;
            }
            assert_eq!(result, [Some(1), Some(1), Some(2), Some(2)]);
        }
    }
}
#[test]
fn paired_exchange_legal_only_simultaneously() {
    let b = fixture(true);
    let p = initial();
    let mut state = ScalarAssignmentState::new(&b, &p);
    let pair = [(0, Some(1)), (2, Some(0))];
    for edit in pair {
        assert!(!state.assignment_feasible_after_edits(&b, &p, &[edit]));
    }
    assert!(state.assignment_feasible_after_edits(&b, &p, &pair));
    assert!(state.assignment_feasible_after_edits(&b, &p, &[pair[1], pair[0]]));
}

#[test]
fn guided_rematches_repair_an_occupied_position_before_the_unguided_control() {
    use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
    use crate::phase::construction::grouped_scalar::{
        assignment_cycle::CycleWindowCursor, assignment_pair::PairWindowCursor,
    };
    use crate::planning::ScalarGroup;

    // Four required slots share one shift. Worker 3 prefers the first position,
    // but every worker is already at capacity, so no single transfer is legal.
    let plan = ValuePlan {
        assignments: (0..4).map(Some).collect(),
        sequences: vec![0; 4],
        score: None,
    };
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "ValueRow",
        |s: &ValuePlan| s.assignments.len(),
        "value",
        |s, e, _| s.assignments[e],
        |s, e, _, v| s.assignments[e] = v,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2, 3],
        },
        true,
    );
    let spec = ScalarGroup::assignment("values", ScalarTarget::from_descriptor_index(0, "value"))
        .with_required_entity(|_: &ValuePlan, _| true)
        .with_capacity_key(|_, _, worker| Some(worker))
        .with_sequence_key(|s, row, _| Some(s.sequences[row]))
        .with_position_key(|_, row| i64::from(row == 3));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        unreachable!()
    };

    for (width, control, guided) in [
        (2, [1, 0, 2, 3], [0, 1, 3, 2]),
        (3, [1, 2, 0, 3], [0, 2, 3, 1]),
    ] {
        let first = |guide_penalties| {
            let mut state = ScalarAssignmentState::new(&group, &plan);
            state.guide_penalties = guide_penalties;
            let mut opts = options(0);
            opts.max_rematch_size = width;
            let candidate = if width == 2 {
                PairWindowCursor::rematch(&group, &plan, &mut state, opts, &mut || false)
                    .unwrap()
                    .next(&group, &plan, &mut state, &mut || false)
            } else {
                CycleWindowCursor::augmenting(&group, &plan, &mut state, opts, &mut || false)
                    .unwrap()
                    .next(&group, &plan, &mut state, &mut || false)
            }
            .unwrap();
            let edits: Vec<_> = candidate
                .edits()
                .iter()
                .map(|edit| (edit.entity_index, edit.to_value))
                .collect();
            assert_eq!(edits.len(), width);
            assert!(state.assignment_feasible_after_edits(&group, &plan, &edits));
            let mut roster = [0, 1, 2, 3];
            for (row, value) in edits {
                assert!(!state.assignment_feasible_after_edits(&group, &plan, &[(row, value)]));
                roster[row] = value.unwrap();
            }
            roster
        };
        assert_eq!(first(false), control);
        assert_eq!(first(true), guided);
    }
}

#[test]
fn two_destinations_for_one_entity_rejected() {
    let b = constrained();
    let p = initial();
    let mut state = ScalarAssignmentState::new(&b, &p);
    assert!(!state.assignment_feasible_after_edits(&b, &p, &[(2, Some(2)), (2, Some(1))]));
}
#[test]
fn forbidden_edge_across_window() {
    let b = constrained();
    let mut p = initial();
    p.score = Some(Default::default());
    let mut state = ScalarAssignmentState::new(&b, &p);
    state.guide_penalties = true;
    let mut opts = options(0);
    opts.value_candidate_limit = None;
    let index = assigned_value_sequence_index(&state, opts);
    let mut block = ValueBlockReassignmentCursor::new(opts, &index);
    assert!(block
        .next(&index, &b, &p, &mut state, &mut || false)
        .is_none());
}
#[test]
fn rollback_restores_sparse_membership() {
    let b = constrained();
    let p = initial();
    let mut state = ScalarAssignmentState::new(&b, &p);
    state.guide_penalties = true;
    let before = state.index_snapshot();
    let mut opts = options(0);
    opts.value_candidate_limit = None;
    let index = assigned_value_sequence_index(&state, opts);
    let mut calls = 0;
    let mut block = ValueBlockReassignmentCursor::new(opts, &index);
    assert!(block
        .next(&index, &b, &p, &mut state, &mut || {
            calls += 1;
            false
        })
        .is_some());
    for limit in 0..calls {
        let mut count = 0;
        let mut block = ValueBlockReassignmentCursor::new(opts, &index);
        assert!(block
            .next(&index, &b, &p, &mut state, &mut || {
                count += 1;
                count == limit + 1
            })
            .is_none());
        assert_eq!(state.index_snapshot(), before);
        assert_eq!(
            block
                .next(&index, &b, &p, &mut state, &mut || false)
                .unwrap()
                .edits()
                .len(),
            4
        );
    }
}

#[test]
fn repaired_windows_preserve_the_entire_roster_across_sizes() {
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
            values_for_entity: |s: &ValuePlan, e, _| match s.assignments[e] {
                Some(0) => &[0, 1],
                Some(1) => &[1, 2],
                _ => std::slice::from_ref(s.assignments[e].as_ref().unwrap()),
            },
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("values", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_: &ValuePlan, _| true)
            .with_capacity_key(|s: &ValuePlan, e, v| Some(s.sequences[e] * 128 + v))
            .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e]));
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    let mut opts = options(0);
    opts.max_depth = 2;
    opts.max_rematch_size = 4;
    opts.value_candidate_limit = None;
    for workers in [5, 12, 21, 30, 40, 50, 60, 80, 100, 120] {
        for days in [28, 56] {
            // Worker 2 can cover either displaced shift. All other workers
            // outside the interacting pair have a single legal assignment.
            let width = workers - 1;
            let plan = ValuePlan {
                assignments: (0..days)
                    .flat_map(|_| (0..workers).filter(|&v| v != 2).map(Some))
                    .collect(),
                sequences: (0..days)
                    .flat_map(|d| std::iter::repeat_n(d, width))
                    .collect(),
                score: None,
            };
            let mut state = ScalarAssignmentState::new(&group, &plan);
            state.guide_penalties = true;
            let before = state.index_snapshot();
            let index = assigned_value_sequence_index(&state, opts);
            let mut cursor = ValueBlockReassignmentCursor::new(opts, &index);
            for day in 0..days - 1 {
                let m = cursor
                    .next(&index, &group, &plan, &mut state, &mut || false)
                    .unwrap();
                let mut expected = plan.assignments.clone();
                for d in [day, day + 1] {
                    expected[d * width] = Some(1);
                    expected[d * width + 1] = Some(2);
                }
                let mut actual = plan.assignments.clone();
                assert_eq!(m.edits().len(), 4);
                for edit in m.edits() {
                    actual[edit.entity_index] = edit.to_value;
                }
                assert_eq!(
                    actual, expected,
                    "{workers} workers, {days} days, day {day}"
                );
            }
            assert_eq!(state.index_snapshot(), before);
        }
    }
}

#[test]
fn nominated_line_leads_each_window_without_changing_coverage() {
    use crate::phase::construction::grouped_scalar::assignment_block::{
        ValueLongWindowCursor, ValueWindowCursor,
    };
    let binding = binding();
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(2), Some(0), Some(1), Some(2)],
        sequences: vec![0, 0, 0, 1, 1, 1],
        score: None,
    };
    for offset in [0, 1, 2, 5, usize::MAX] {
        let mut opts = options(offset);
        opts.max_depth = 2;
        opts.max_rematch_size = 2;
        let walk = |target| {
            let mut state = ScalarAssignmentState::new(&binding, &plan);
            state.sequence_target = target;
            let index = assigned_value_sequence_index(&state, opts);
            let mut short = ValueWindowCursor::new(opts, &index);
            let mut long = ValueLongWindowCursor::new(opts, &index);
            let mut block = ValueBlockReassignmentCursor::new(opts, &index);
            let mut moves = Vec::new();
            for kind in 0..3 {
                let mut first = true;
                while let Some(m) = match kind {
                    0 => short.next(&index, &binding, &plan, &mut state, &mut || false),
                    1 => long.next(&index, &binding, &plan, &mut state, &mut || false),
                    _ => block.next(&index, &binding, &plan, &mut state, &mut || false),
                } {
                    if first && target.is_some() {
                        assert!(
                            m.edits()
                                .iter()
                                .any(|e| plan.assignments[e.entity_index] == target),
                            "window {kind} target {target:?}"
                        );
                    }
                    first = false;
                    moves.push((
                        kind,
                        m.edits()
                            .iter()
                            .map(|e| (e.entity_index, e.to_value))
                            .collect::<Vec<_>>(),
                    ));
                }
                assert!(!first);
            }
            moves.sort_unstable();
            moves
        };
        let baseline = walk(None);
        for target in 0..3 {
            assert_eq!(walk(Some(target)), baseline);
        }
    }
}

#[test]
fn dense_window_stop_preserves_the_next_candidate() {
    use crate::phase::construction::grouped_scalar::{
        assignment_block::{ValueLongWindowCursor, ValueWindowCursor},
        assignment_value_cycle::ValueWindowCycleCursor,
        assignment_value_release::ValueRunReleaseCursor,
        assignment_value_run::ValueRunGapSwapCursor,
    };
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    let group = binding();
    let width = GENERATION_POLL_INTERVAL * 2 + 1;
    let mut plan = ValuePlan {
        assignments: vec![Some(0); width],
        sequences: vec![0; width],
        score: None,
    };
    plan.assignments.extend([Some(0), Some(1), Some(2)]);
    plan.sequences.extend([1, 1, 1]);
    let mut opts = options(0);
    opts.max_depth = 2;
    opts.max_rematch_size = 2;
    macro_rules! interrupted {
        ($cursor:ident, $initial_polls:expr, $size:expr) => {{
            let mut state = ScalarAssignmentState::new(&group, &plan);
            let before = state.index_snapshot();
            let index = assigned_value_sequence_index(&state, opts);
            let mut cursor = $cursor::new(opts, &index);
            let mut polls = 0;
            let stopped = cursor.next(&index, &group, &plan, &mut state, &mut || {
                polls += 1;
                polls > $initial_polls
            });
            assert!(stopped.is_none(), "{} ignored stop", stringify!($cursor));
            assert_eq!(polls, $initial_polls + 1);
            assert_eq!(before, state.index_snapshot());
            let mut first = $cursor::new(opts, &index);
            let mut pull = |c: &mut $cursor| {
                c.next(&index, &group, &plan, &mut state, &mut || false)
                    .unwrap()
                    .edits()
                    .iter()
                    .map(|edit| (edit.entity_index, edit.to_value))
                    .collect::<Vec<_>>()
            };
            let retried = pull(&mut cursor);
            assert_eq!(retried.len(), $size);
            assert_eq!(retried, pull(&mut first));
            assert_eq!(before, state.index_snapshot());
        }};
    }
    interrupted!(ValueWindowCursor, 1, width + 2);
    interrupted!(ValueLongWindowCursor, 1, width + 2);
    interrupted!(ValueBlockReassignmentCursor, 1, width + 1);
    interrupted!(ValueWindowCycleCursor, 1, width + 3);
    interrupted!(ValueRunReleaseCursor, 1, width + 1);
    // Put the second zero across the gap at key 1. Scan three keys to load
    // the pair and enter the first release before stopping in its dense bucket.
    plan.sequences[width] = 2;
    interrupted!(ValueRunGapSwapCursor, 4, width + 1);
}
