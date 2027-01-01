use super::*;

#[path = "interval/exchange.rs"]
mod exchange;
use crate::heuristic::r#move::Move;
use crate::phase::construction::grouped_scalar::{
    assignment_value_index::assigned_value_sequence_index,
    assignment_value_interval::IntervalCursor, ScalarAssignmentMoveCursor, ScalarAssignmentState,
};

fn endpoint(
    trial: &crate::heuristic::r#move::CompoundScalarMove<ValuePlan>,
    end: usize,
) -> Vec<(usize, Option<usize>)> {
    let mut edits: Vec<_> = trial.edits()[..end]
        .iter()
        .map(|e| (e.entity_index, e.to_value))
        .collect();
    edits.sort_unstable();
    edits
}

#[test]
fn interval_stream_reaches_every_pair_start_and_length_once_despite_other_families() {
    let group = binding();
    let plan = ValuePlan {
        assignments: (0..30).map(|row| Some(row % 3)).collect(),
        sequences: (0..30).map(|row| row / 3).collect(),
        score: None,
    };
    for (enabled, rotation) in [(false, 0), (true, 0), (true, 7), (true, usize::MAX)] {
        let mut opts = options(rotation).with_max_moves(usize::MAX);
        opts.max_rematch_size = 8;
        let state = ScalarAssignmentState::new(&group, &plan);
        let before = state.index_snapshot();
        let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(opts, state)
            .with_interval_prefixes(enabled);
        let mut seen = std::collections::BTreeSet::new();
        let mut endpoints = std::collections::BTreeSet::new();
        while let Some(mut trial) = cursor.next_move_with_control(&group, &plan, &mut || false) {
            let Some(ends) = trial.prefix_ends() else {
                assert!(endpoints.insert(endpoint(&trial, trial.edits().len())));
                continue;
            };
            for &end in ends {
                assert!(endpoints.insert(endpoint(&trial, end)));
            }
            assert!(!trial.is_doable_on(&plan));
            assert!(trial.entity_indices().is_empty());
            let edits = trial.edits();
            let ptr = edits.as_ptr();
            let start = plan.sequences[edits[0].entity_index];
            let a = edits[0].entity_index % 3;
            let b = edits[1].entity_index % 3;
            assert_ne!(a, b);
            assert!(seen.insert((a.min(b), a.max(b), start)));
            assert_eq!(ends.last(), Some(&edits.len()));
            assert!(ends.iter().all(|&end| end % 2 == 0 && end <= 16));
            for (i, pair) in edits.as_chunks::<2>().0.iter().enumerate() {
                let base = 3 * (start + i);
                for (edit, from, to) in [(&pair[0], a, b), (&pair[1], b, a)] {
                    assert_eq!((edit.entity_index, edit.to_value), (base + from, Some(to)));
                }
            }
            let first = ends[0];
            let indices: Vec<_> = endpoint(&trial, first).into_iter().map(|e| e.0).collect();
            trial.select_prefix(first);
            assert!(trial.prefix_ends().is_none());
            assert!(trial.is_doable_on(&plan));
            assert_eq!(trial.edits().as_ptr(), ptr);
            assert_eq!(trial.edits().len(), first);
            assert_eq!(trial.entity_indices(), indices);
        }
        assert_eq!(seen.is_empty(), !enabled);
        if enabled {
            for (a, b) in [(0, 1), (0, 2), (1, 2)] {
                for start in 0..10 {
                    let mut expected = Vec::new();
                    for day in start..10.min(start + 8) {
                        expected.extend([(3 * day + a, Some(b)), (3 * day + b, Some(a))]);
                        assert!(endpoints.contains(&expected), "missing {expected:?}");
                    }
                }
            }
        }
        assert_eq!(cursor.into_state().index_snapshot(), before);
    }
}

#[test]
fn interval_reopens_reach_all_pair_starts_even_when_axes_rotate_together() {
    let group = binding();
    let plan = ValuePlan {
        assignments: (0..27).map(|row| Some(row % 3)).collect(),
        sequences: (0..27).map(|row| row / 3).collect(),
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
    use crate::stats::choice::{Ledger, Trial};
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 2);
    work.protect_effects = true;
    work.learn_family = true;
    let mut starts = std::collections::BTreeSet::new();
    for rotation in 0..27 {
        let opts = options(rotation).with_max_moves(usize::MAX);
        let index = assigned_value_sequence_index(&state, opts);
        let opening = IntervalCursor::new(opts, &index, rotation)
            .next(&index, &group, &plan, &mut state, &mut || false)
            .unwrap();
        let first = endpoint(&opening, 2);
        assert!(starts.insert((first[0].0, first[1].0)));
        for speculative in [true, false] {
            work.start_step();
            assert_eq!(
                work.interval_rank(),
                rotation,
                "discarded interval moved the frontier"
            );
            let mut covered = false;
            let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(
                options(rotation).with_max_moves(usize::MAX),
                state,
            )
            .with_interval_prefixes(true);
            let slot = usize::from(speculative);
            work.slot(slot);
            loop {
                let trial = cursor
                    .pull_family(&group, &plan, &mut || false, &mut work)
                    .unwrap();
                work.attempt(0, 0, true, false);
                let interval = trial.prefix_ends().is_some();
                covered |= match trial.prefix_ends() {
                    Some(ends) => ends.iter().any(|&end| endpoint(&trial, end) == first),
                    None => endpoint(&trial, trial.edits().len()) == first,
                };
                work.consume(
                    slot,
                    if speculative && interval {
                        Trial::Speculative
                    } else {
                        Trial::Reject
                    },
                );
                if interval {
                    // Earlier families may already own the opening endpoint.
                    assert!(covered, "opening was neither yielded nor covered");
                    break;
                }
            }
            state = cursor.into_state();
        }
    }
    assert_eq!(starts.len(), 27);
}

#[test]
fn interval_joins_both_cuts_in_one_trial_then_covers_remaining_ends() {
    let group = binding();
    let plan = ValuePlan {
        assignments: [0, 0, 1, 1, 0, 0].map(Some).into(),
        sequences: (0..6).collect(),
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let opts = options(0);
    let index = assigned_value_sequence_index(&state, opts);
    let mut total = 0;
    IntervalCursor::new(opts, &index, 1)
        .next(&index, &group, &plan, &mut state, &mut || {
            total += 1;
            false
        })
        .unwrap();
    assert!(total > 0);
    for cancel in 0..=total {
        let mut cursor = IntervalCursor::new(opts, &index, 1);
        let mut polls = 0;
        if cancel > 0 {
            assert!(cursor
                .next(&index, &group, &plan, &mut state, &mut || {
                    polls += 1;
                    polls == cancel
                })
                .is_none());
        }
        let mut seen = std::collections::BTreeSet::new();
        while let Some(trial) = cursor.next(&index, &group, &plan, &mut state, &mut || false) {
            let start = trial.edits()[0].entity_index;
            let ends = trial.prefix_ends().unwrap();
            if seen.is_empty() {
                assert_eq!((start, ends), (2, &[2][..]));
            }
            for &end in ends {
                assert!(seen.insert((start, end)));
            }
        }
        assert_eq!(
            seen.len(),
            (1..=6).map(|n| n.min(opts.max_rematch_size)).sum::<usize>()
        );
    }
}

#[test]
fn interval_joins_right_cut_when_left_cut_is_neutral() {
    let group = binding();
    let plan = ValuePlan {
        assignments: [0, 0, 1, 1, 1, 1].map(Some).into(),
        sequences: (0..6).collect(),
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let opts = options(0);
    let index = assigned_value_sequence_index(&state, opts);
    for (rank, first) in [(1, 0), (2, 2), (3, 3)] {
        let mut cursor = IntervalCursor::new(opts, &index, rank);
        let mut seen = std::collections::BTreeSet::new();
        while let Some(trial) = cursor.next(&index, &group, &plan, &mut state, &mut || false) {
            let start = trial.edits()[0].entity_index;
            let ends = trial.prefix_ends().unwrap();
            if seen.is_empty() {
                assert_eq!(start, first);
                if rank == 1 {
                    assert_eq!(ends, &[2]);
                }
            }
            for &end in ends {
                assert!(seen.insert((start, end)));
            }
        }
        assert_eq!(
            seen.len(),
            (1..=6).map(|n| n.min(opts.max_rematch_size)).sum::<usize>()
        );
    }
}

#[test]
fn interval_skips_forbidden_edges_and_trims_tail_without_mutating_the_base() {
    use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
    use crate::planning::ScalarGroup;
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(0), Some(1), Some(0), Some(1)],
        sequences: vec![0, 1, 2, 3, 4],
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
            values_for_entity: |_, _, _| &[0, 1],
        },
        true,
    );
    let declaration =
        ScalarGroup::assignment("interval", ScalarTarget::from_descriptor_index(0, "value"))
            .with_sequence_key(|s: &ValuePlan, e, _| Some(s.sequences[e]))
            .with_capacity_key(|s: &ValuePlan, e, v| Some(2 * s.sequences[e] + v))
            .with_assignment_rule(|s: &ValuePlan, left, x, right, y| {
                assert_eq!(s.assignments, [Some(0), Some(0), Some(1), Some(0), Some(1)]);
                !(x == 1 && y == 1 && matches!((left, right), (1, 2) | (3, 4)))
            });
    let ScalarGroupBindingKind::Assignment(group) = bind_scalar_groups(vec![declaration], &[slot])
        .remove(0)
        .kind
    else {
        unreachable!()
    };
    let opts = options(0);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let before = state.index_snapshot();
    let index = assigned_value_sequence_index(&state, opts);
    for cancel in [None, Some(1), Some(3), Some(5)] {
        let mut cursor = IntervalCursor::new(opts, &index, 0);
        if let Some(at) = cancel {
            let mut polls = 0;
            assert!(cursor
                .next(&index, &group, &plan, &mut state, &mut || {
                    polls += 1;
                    polls >= at
                })
                .is_none());
            assert_eq!(polls, at);
        }
        let trial = cursor
            .next(&index, &group, &plan, &mut state, &mut || false)
            .unwrap();
        assert_eq!(trial.prefix_ends(), Some(&[1, 3][..]));
        assert_eq!(trial.edits().len(), 3);
        assert_eq!(trial.edits()[0].entity_index, 0);
        assert_eq!(state.index_snapshot(), before);
    }
}

#[test]
fn interval_never_crosses_pinned_rows_or_counts_sparse_gaps_as_one_point() {
    let group = binding();
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(1), Some(0)],
        sequences: vec![0, 4, usize::MAX - 1, usize::MAX],
        score: None,
    };
    let opts = options(0);
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let index = assigned_value_sequence_index(&state, opts);
    let mut cursor = IntervalCursor::new(opts, &index, 0);
    for row in 0..3 {
        let trial = cursor
            .next(&index, &group, &plan, &mut state, &mut || false)
            .unwrap();
        assert_eq!(trial.prefix_ends(), Some(&[1][..]));
        assert_eq!(trial.edits()[0].entity_index, row);
    }
    assert!(cursor
        .next(&index, &group, &plan, &mut state, &mut || false)
        .is_none());
}

#[test]
fn window_validation_transfers_the_discovered_trail_in_bucket_order() {
    use crate::phase::construction::grouped_scalar::{
        assignment_block::window_edits, assignment_stream::Probes, move_build::move_from_window,
    };
    let group = binding();
    let plan = ValuePlan {
        assignments: vec![Some(0), Some(1), Some(0), Some(1)],
        sequences: vec![0, 0, 1, 1],
        score: None,
    };
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let edits = window_edits(
        &group,
        &plan,
        &state,
        [
            (1, 1, Some(0)),
            (1, 0, Some(1)),
            (0, 1, Some(0)),
            (0, 0, Some(1)),
        ],
        &mut || false,
    )
    .unwrap();
    let origin = edits.as_ptr();
    let candidate = move_from_window(
        &group,
        &plan,
        &mut state,
        edits,
        "swap",
        &mut Probes::default(),
    )
    .unwrap();
    assert_eq!(candidate.edits().as_ptr(), origin);
    assert!(candidate
        .edits()
        .iter()
        .map(|edit| (edit.entity_index, edit.to_value))
        .eq([(3, Some(0)), (2, Some(1)), (1, Some(0)), (0, Some(1))]));
}
