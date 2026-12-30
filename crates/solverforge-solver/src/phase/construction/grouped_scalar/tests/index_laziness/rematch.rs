use super::*;

#[test]
fn interval_trial_lends_the_solution_and_only_commits_a_selected_capacity_safe_prefix() {
    use crate::heuristic::r#move::Move;
    let (binding, mut plan) = fixture_with("interval", |s| {
        s.with_capacity_key(|_, row, value| Some((row / 2) * 2 + value))
    });
    plan.values = vec![Some(0), Some(1), Some(0), Some(1)];
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 1, 0);
    let family = AssignmentMoveFamily::ValueLongWindowSwap;
    let state = ScalarAssignmentState::new(&binding, &plan);
    let mut cursor = ScalarAssignmentMoveCursor::from_family_range_with_state(
        options, family, family, false, state,
    )
    .with_interval_prefixes(true);
    let before = CLONES.load(Ordering::Relaxed);
    let mut trial = cursor
        .pull_family(&binding, &plan, &mut || false, &mut ())
        .unwrap();
    assert_eq!(trial.prefix_ends(), Some(&[2, 4][..]));
    assert!(cursor
        .pull_family(&binding, &plan, &mut || false, &mut ())
        .is_none());
    drop(cursor);
    trial.select_prefix(2);
    assert_eq!(CLONES.load(Ordering::Relaxed), before);
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>());
    let mut director = ScoreDirector::simple(plan, descriptor, |_, _| 4);
    let undo = trial.do_move(&mut director);
    assert_eq!(
        director.working_solution().values,
        [Some(1), Some(0), Some(0), Some(1)]
    );
    trial.undo_move(&mut director, undo);
    assert_eq!(
        director.working_solution().values,
        [Some(0), Some(1), Some(0), Some(1)]
    );
}

#[test]
fn interval_family_retries_after_a_single_stop_signal() {
    let (binding, mut plan) = fixture("interval");
    plan.values = vec![Some(0), Some(1)];
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 1, 0);
    let family = AssignmentMoveFamily::ValueLongWindowSwap;
    for cutoff in 1.. {
        let state = ScalarAssignmentState::new(&binding, &plan);
        let mut cursor = ScalarAssignmentMoveCursor::from_family_range_with_state(
            options, family, family, false, state,
        )
        .with_interval_prefixes(true);
        let mut polls = 0;
        let trial = cursor.next_move_with_control(&binding, &plan, &mut || {
            polls += 1;
            polls == cutoff
        });
        assert_eq!(trial.is_none(), polls >= cutoff, "poll {cutoff}");
        let trial = trial
            .or_else(|| cursor.next_move_with_control(&binding, &plan, &mut || false))
            .unwrap_or_else(|| panic!("lost interval after poll {cutoff}"));
        assert_eq!(trial.prefix_ends(), Some(&[1, 2][..]));
        if polls < cutoff {
            break;
        }
    }
}

fn moves(
    family: AssignmentMoveFamily,
    guided: bool,
    offset: usize,
    positions: bool,
) -> Vec<Vec<(usize, Option<usize>)>> {
    let (binding, mut plan) = fixture_with("rematch", |s| {
        let s = s.with_sequence_key(|_, _, _| Some(7));
        if positions {
            s.with_position_key(|_, row| if row < 3 { 11 } else { 23 })
        } else {
            s
        }
    });
    plan.values = (0..4).map(Some).collect();
    let options = ScalarAssignmentMoveOptions::for_selector(
        ScalarGroupLimits::new(),
        None,
        usize::MAX,
        offset,
    );
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    state.guide_penalties = guided;
    let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
        options, family, family, false, state,
    );
    let before = cursor.state.index_snapshot();
    let mut result = Vec::new();
    while let Some(candidate) = cursor.pull_family(&binding, &plan, &mut || false, &mut ()) {
        result.push(
            candidate
                .edits()
                .iter()
                .map(|edit| (edit.entity_index, edit.to_value))
                .collect(),
        );
        assert_eq!(cursor.state.index_snapshot(), before);
    }
    result
}

#[test]
fn guided_rematches_visit_position_changes_first_without_losing_permutations() {
    use AssignmentMoveFamily::*;
    for family in [Rematch, AugmentingRematch] {
        for offset in 0..4 {
            let mut expected = moves(family, false, offset, true);
            let local = |edits: &Vec<(usize, Option<usize>)>| edits.iter().all(|&(row, _)| row < 3);
            if offset == 0 {
                assert!(local(&expected[0]));
                assert!(expected.iter().any(|e| !local(e)));
            }
            expected.sort_by_key(local);
            assert_eq!(
                moves(family, true, offset, true),
                expected,
                "{family:?} at {offset}"
            );
            assert_eq!(
                moves(family, true, offset, false),
                moves(family, false, offset, false)
            );
        }
    }
}

#[test]
fn interrupted_same_position_cycle_retries_the_first_direction() {
    let (binding, mut plan) = fixture_with("cycle", |s| s.with_position_key(|_, _| 11));
    plan.values = (0..3).map(Some).collect();
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    state.guide_penalties = true;
    let before = state.index_snapshot();
    for cutoff in 1.. {
        let mut cursor =
            CycleWindowCursor::augmenting(&binding, &plan, &mut state, options, &mut || false)
                .unwrap();
        let mut polls = 0;
        let candidate = cursor.next(&binding, &plan, &mut state, &mut || {
            polls += 1;
            polls >= cutoff
        });
        let stopped = polls >= cutoff;
        assert_eq!(candidate.is_none(), stopped);
        let first = candidate
            .or_else(|| cursor.next(&binding, &plan, &mut state, &mut || false))
            .unwrap();
        assert_eq!(
            first
                .edits()
                .iter()
                .map(|edit| (edit.entity_index, edit.to_value))
                .collect::<Vec<_>>(),
            [(0, Some(1)), (1, Some(2)), (2, Some(0))]
        );
        assert_eq!(state.index_snapshot(), before);
        if !stopped {
            break;
        }
    }
}
#[test]
fn family_opens_share_one_validated_position_order_and_sparse_axes() {
    use AssignmentMoveFamily::*;
    static POSITIONS: AtomicUsize = AtomicUsize::new(0);
    static SEQUENCES: AtomicUsize = AtomicUsize::new(0);
    let (binding, mut plan) = fixture_with("order", |s| {
        s.with_position_key(|p, i| {
            POSITIONS.fetch_add(1, Ordering::Relaxed);
            let key = (i % 7) as i64;
            if p.values[0] == Some(3) {
                -key
            } else {
                key
            }
        })
        .with_entity_order(|_, i| -(i as i64))
        .with_sequence_key(|_, i, _| {
            SEQUENCES.fetch_add(1, Ordering::Relaxed);
            Some(i / 4)
        })
    });
    for size in [64, 4096] {
        plan.values = (0..size).map(|i| Some(i % 4)).collect();
        let mut state = ScalarAssignmentState::new(&binding, &plan);
        assert!(state.positions.is_none() && state.axes.is_none());
        for (offset, first, sorts, updates) in [
            (0, 0, 1, size),
            (1, 0, 1, 0),
            (usize::MAX, 1, 1, 1),
            (3, 3, 2, 0),
            (7, 0, 3, 1),
        ] {
            plan.values[0] = Some(first);
            state.refresh_rows(&binding, &plan, [(0, Some(first))], false);
            let opts = ScalarAssignmentMoveOptions::for_selector(
                ScalarGroupLimits::new(),
                None,
                256,
                offset,
            );
            let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(opts, state);
            SEQUENCES.store(0, Ordering::Relaxed);
            POSITIONS.store(0, Ordering::Relaxed);
            let mut work = crate::stats::choice::Ledger::new(vec![vec![0]], 1);
            for family in [
                Rematch,
                Swap,
                PairedReassignment,
                AugmentingRematch,
                EjectionReinsert,
                ValueWindowSwap,
                ValueWindowCycle,
            ] {
                cursor
                    .open_family_cursor(&binding, &plan, family, opts, &mut || false, &mut work)
                    .unwrap();
            }
            assert_eq!(
                work.meter.index_rows,
                cursor.state.sequence_entries().len() as u128
            );
            assert_eq!(POSITIONS.load(Ordering::Relaxed), size);
            assert_eq!(SEQUENCES.load(Ordering::Relaxed), 0);
            let mut expected = (0..size).collect::<Vec<_>>();
            expected.sort_by_key(|&i| {
                (
                    if first == 3 {
                        -((i % 7) as i64)
                    } else {
                        (i % 7) as i64
                    },
                    std::cmp::Reverse(i),
                )
            });
            expected.rotate_left(offset % size);
            assert_eq!(cursor.state.position_rows(), expected);
            assert_eq!(cursor.state.positions.as_ref().unwrap().sorts, sorts);
            let index = cursor.index_cache.as_ref().unwrap();
            let mut values = [0, 1, 2, 3];
            values.rotate_left(offset % 4);
            let mut keys = (0..size / 4).collect::<Vec<_>>();
            keys.rotate_left(offset % (size / 4));
            assert!(index.values.iter().copied().eq(values));
            assert!(index.sequence_keys.iter().copied().eq(keys));
            assert_eq!(index.values.refills, 1);
            assert_eq!(index.sequence_keys.refills, 1);
            state = cursor.into_state();
            let axes = state.axes.as_mut().unwrap();
            assert_eq!(std::mem::take(&mut axes.updates), updates);
        }
    }
}

#[test]
fn capacity_reuses_canonical_buckets_and_rechecks_solution_order() {
    static READS: AtomicUsize = AtomicUsize::new(0);
    let (binding, mut plan) = fixture_with("capacity", |s| {
        s.with_capacity_key(|_, _, v| Some(v))
            .with_required_entity(|_, row| row == 1)
            .with_entity_order(|p, row| {
                READS.fetch_add(1, Ordering::Relaxed);
                if p.values[5].is_none() {
                    -(row as i64)
                } else {
                    row as i64
                }
            })
    });
    plan.values = vec![Some(0), Some(1), Some(0), Some(1), Some(0), None];
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let spill = state.capacity_occupants(0).as_ptr();
    for _ in 0..2 {
        READS.store(0, Ordering::Relaxed);
        state
            .prepare_capacity_conflicts(&binding, &plan, &mut || false)
            .unwrap();
        assert_eq!(state.capacity_conflict(0), Some([1, 3].as_slice()));
        let rows = state.capacity_conflict(1).unwrap();
        assert_eq!(rows, [4, 2, 0]);
        assert_eq!(rows.as_ptr(), spill);
    }
    // One validation per occupant and per conflict head, no re-sort.
    assert_eq!(READS.load(Ordering::Relaxed), 7);
    plan.values[5] = Some(2);
    state.refresh_rows(&binding, &plan, [(5, Some(2))], false);
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    assert_eq!(state.capacity_conflict(1).unwrap(), [0, 2, 4]);
    plan.values[1] = Some(2);
    state.refresh_rows(&binding, &plan, [(1, Some(2))], false);
    state
        .prepare_capacity_conflicts(&binding, &plan, &mut || false)
        .unwrap();
    assert_eq!(state.capacity_conflict(0).unwrap(), [1, 5]);
    assert_eq!(state.capacity_conflict(1).unwrap(), [0, 2, 4]);
    assert!(state.capacity_conflict(2).is_none());
}

#[test]
fn capacity_retry_preserves_order_at_every_poll() {
    let (binding, mut plan) = fixture_with("capacity", |s| {
        s.with_capacity_key(|_, _, v| Some(v))
            .with_entity_order(|_, row| -(row as i64))
    });
    plan.values = vec![Some(0), Some(1), Some(1), Some(0)];
    let family = AssignmentMoveFamily::Capacity;
    let drain = |cancel| {
        let options =
            ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 16, 7);
        let state = ScalarAssignmentState::new(&binding, &plan);
        let mut cursor = ScalarAssignmentMoveCursor::<_, false>::from_family_range_with_state(
            options, family, family, false, state,
        );
        let mut polls = 0;
        let mut rows = Vec::new();
        loop {
            let start = polls;
            let mov = cursor.next_move_with_control(&binding, &plan, &mut || {
                polls += 1;
                polls == cancel
            });
            if let Some(mov) = mov {
                rows.extend(union_edit_rows(&mov));
            } else if start >= cancel || polls != cancel {
                break;
            }
        }
        (rows, polls)
    };
    let (expected, polls) = drain(0);
    assert_eq!(expected, [(3, None), (0, None), (2, None), (1, None)]);
    for cancel in 1..=polls {
        assert_eq!(drain(cancel).0, expected, "poll {cancel}");
    }
}

#[test]
fn pooled_axes_recheck_each_key_set_and_retry_interrupted_refills() {
    let (binding, mut plan) = fixture("axes");
    let chunk = crate::phase::control::GENERATION_POLL_INTERVAL;
    plan.values = vec![Some(0); chunk + 2];
    plan.values[0] = Some(1);
    plan.values[chunk + 1] = None;
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let family = AssignmentMoveFamily::ValueWindowSwap;
    let mut storage = None;
    for (step, (changes, target, refills)) in [
        (&[][..], 1, (1, 1)),
        // Both keys temporarily disappear during retraction.
        (&[(0, Some(0)), (1, Some(1))], 0, (1, 1)),
        // Same cardinality, different value.
        (&[(1, Some(2))], 2, (2, 1)),
        // Same cardinality, different sequence. Cancel after one chunk.
        (&[(0, None), (chunk + 1, Some(0))], 0, (2, 3)),
        (&[], 2, (2, 3)),
    ]
    .into_iter()
    .enumerate()
    {
        for &(row, value) in changes {
            plan.values[row] = value;
        }
        state.refresh_rows(&binding, &plan, changes.iter().copied(), false);
        state.sequence_target = Some(target);
        let offset = usize::MAX - step;
        let options =
            ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 256, offset);
        let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(options, state);
        if step >= 3 {
            let mut polls = 0;
            let cancel = if step == 3 { 3 } else { 2 };
            assert!(cursor
                .value_index(
                    &mut || {
                        polls += 1;
                        polls == cancel
                    },
                    &mut ()
                )
                .is_none());
            assert!(cursor.index_cache.is_none());
        }
        cursor
            .open_family_cursor(&binding, &plan, family, options, &mut || false, &mut ())
            .unwrap();
        let index = cursor.index_cache.as_ref().unwrap();
        let ptrs = (
            index.values.canonical().as_ptr(),
            index.sequence_keys.canonical().as_ptr(),
        );
        assert_eq!(*storage.get_or_insert(ptrs), ptrs);
        assert_eq!((index.values.refills, index.sequence_keys.refills), refills);
        assert_eq!(index.target, Some(target));
        let mut values = [0, if step < 2 { 1 } else { 2 }];
        let start = usize::from(step >= 3);
        let mut keys = (start..=start + chunk).collect::<Vec<_>>();
        assert_eq!(index.values.canonical(), values);
        assert_eq!(index.sequence_keys.canonical(), keys);
        values.rotate_left(offset % 2);
        keys.rotate_left(offset % (chunk + 1));
        assert_eq!(
            index.values.position(target),
            values.iter().position(|&v| v == target)
        );
        assert!(index.values.iter().copied().eq(values));
        assert!(index.sequence_keys.window(0, keys.len()).eq(keys));
        state = cursor.into_state();
    }
}
