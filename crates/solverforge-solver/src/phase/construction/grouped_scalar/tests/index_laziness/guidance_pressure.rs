use super::*;
use crate::phase::construction::grouped_scalar::assignment_state::ScalarAssignmentState;
use solverforge_scoring::SequenceMember;

pub(super) fn assert_committed_edit(
    binding: &ScalarAssignmentBinding<Plan>,
    plan: &Plan,
    work: &mut Ledger,
) {
    let opts = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    let first = |ledger: &mut Ledger| {
        let mut state = ScalarAssignmentState::new(binding, plan);
        state.guide_penalties = true;
        let AssignmentFamilyCursor::EntityValues(mut cursor) =
            AssignmentFamilyCursor::reassignment(
                binding,
                plan,
                &mut state,
                opts,
                ledger,
                &mut || false,
            )
            .unwrap()
        else {
            panic!()
        };
        let candidate = cursor
            .next(binding, plan, &mut state, &mut vec![], &mut || false)
            .unwrap();
        let [edit] = candidate.edits() else { panic!() };
        (edit.descriptor_index, edit.entity_index, edit.to_value)
    };
    let mut control = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    control.learn_family = true;
    control.protect_effects = true;
    assert_eq!(first(&mut control), (0, 0, Some(1)));
    assert_eq!(first(work), (0, 1, Some(1)));
}

#[test]
fn row_nomination_changes_the_scored_reassignment_at_equal_and_learned_shares() {
    use crate::heuristic::r#move::Move;
    use crate::stats::choice::Trial;

    let groups = [row_group()];
    let selector = crate::builder::selector::GroupedScalarSelector::new(0, None, Some(1), false);
    let reassignment = AssignmentMoveFamily::Reassignment as usize;
    let penalty = IncrementalUniConstraint::new(
        ConstraintRef::new("", "Avoid two"),
        ImpactType::Penalty,
        source(
            (|p: &Plan| p.values.as_slice()) as fn(&Plan) -> &[Option<usize>],
            ChangeSource::Descriptor(0),
        ),
        |_: &Plan, v: &Option<usize>| *v == Some(2),
        |_: &Option<usize>| SoftScore::of(1),
        false,
    );
    let initial = [Some(0), Some(0), Some(2)];
    let mut director = ScoreDirector::new(
        Plan {
            values: initial.into(),
            score: None,
        },
        (penalty,),
    );
    let mut replay = |learn: bool, guided: bool| {
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        work.learn_family = true;
        work.protect_effects = true;
        let warmup = 16 * FAMILY_COUNT;
        let mut attempts = Vec::new();
        let mut observed = 0;
        for step in 0..warmup + 8 * FAMILY_COUNT {
            let measuring = step >= warmup;
            if step == warmup && learn {
                assert!(work.policies[1].as_mut().unwrap().finish());
            }
            work.start_step();
            assert_eq!(director.calculate_score(), SoftScore::of(-1));
            // Refresh the cached nomination only after identical training histories.
            let generation = if measuring { 2 } else { 0 };
            let mut cursor = selector.open_group(
                &groups,
                &mut None,
                &director,
                MoveStreamContext::default().at_generation(generation),
            );
            let id = cursor
                .pull_group(
                    director.working_solution(),
                    &mut || false,
                    &mut work,
                    |d, subset, rows| {
                        let reads = director.penalized_rows(d, subset, rows);
                        assert_eq!(rows.as_slice(), [2]);
                        if measuring && !guided {
                            rows.clear();
                        }
                        reads
                    },
                    |_, _| panic!("no sequence metadata"),
                )
                .unwrap();
            let candidate = cursor.take_candidate(id);
            let undo = candidate.do_move(&mut director);
            let score = director.calculate_score();
            let reward = !measuring && candidate.edits().len() == 1 && score == SoftScore::of(0);
            work.attempt(0, 0, true, false);
            work.trial(0, 1, true);
            work.report.consumed.clear();
            let trial = if reward {
                Trial::Retain(step)
            } else {
                Trial::Reject
            };
            work.consume(0, trial);
            if reward {
                work.commit(step, None, |_, _, counts| counts.direct_gain += 1);
            }
            if measuring {
                let active = work.penalties.active(0).unwrap();
                assert_eq!(active.contains(&2), guided);
                for &(_, edge, count, yielded, _) in &work.report.consumed {
                    if edge == 0 {
                        continue;
                    }
                    attempts.push((edge, count, yielded));
                    if yielded && edge == reassignment + 1 {
                        observed += 1;
                        let [edit] = candidate.edits() else { panic!() };
                        let row = if guided { 2 } else { 0 };
                        assert_eq!((edit.descriptor_index, edit.entity_index), (0, row));
                        assert_eq!(edit.to_value, Some(1));
                        let mut expected = initial;
                        expected[row] = Some(1);
                        assert_eq!(director.working_solution().values, expected);
                        assert_eq!(score, SoftScore::of(if guided { 0 } else { -1 }));
                    }
                }
            }
            candidate.undo_move(&mut director, undo);
            assert_eq!(director.working_solution().values, initial);
        }
        assert!(observed > 0);
        let shares = work.policies[1].as_ref().unwrap().weights();
        assert_eq!(shares.iter().min() != shares.iter().max(), learn);
        (shares, attempts)
    };
    let fixed = replay(false, false);
    assert_eq!(fixed, replay(false, true));
    let learned = replay(true, false);
    assert_eq!(learned, replay(true, true));
    assert_ne!(fixed.1, learned.1);
}

#[test]
fn pressure_orders_return_on_exhaustion_and_early_step_close() {
    use AssignmentMoveFamily::{OptionalRelease, OptionalTransfer, Reassignment};
    let (binding, mut plan) = fixture_with("optional", |s| s.with_required_entity(|_, _| false));
    plan.values = vec![Some(0), Some(0), Some(2), Some(3), Some(1), None];
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 16, 0);
    let mut state = ScalarAssignmentState::new(&binding, &plan);
    let mut storage = None;
    for drain in [false, true, false] {
        let mut cursor = ScalarAssignmentMoveCursor::with_pooled_state(options, state);
        for kind in [OptionalRelease, OptionalTransfer, Reassignment] {
            let family = cursor
                .open_family_cursor(&binding, &plan, kind, options, &mut || false, &mut ())
                .unwrap();
            cursor
                .family_slots
                .iter_mut()
                .find(|s| s.family == kind)
                .unwrap()
                .cursor = family;
        }
        assert!(cursor.state.pressure_rows.is_empty());
        if drain {
            for slot in &mut cursor.family_slots {
                while next_family_move::<false, _, _>(
                    &mut slot.cursor,
                    None,
                    &binding,
                    &plan,
                    &mut cursor.state,
                    &mut || false,
                )
                .is_some()
                {}
            }
            assert_eq!(cursor.state.pressure_rows.len(), 3);
        }
        state = cursor.into_state();
        assert_eq!(state.pressure_rows.len(), 3);
        assert!(state
            .pressure_rows
            .iter()
            .all(|v| v.is_empty() && v.capacity() >= 5));
        let mut addresses = state
            .pressure_rows
            .iter()
            .map(Vec::as_ptr)
            .collect::<Vec<_>>();
        addresses.sort_unstable();
        if let Some(previous) = &storage {
            assert_eq!(previous, &addresses);
        }
        storage = Some(addresses);
    }
}

#[test]
fn optional_pressure_prices_each_source_once_and_rotates_tied_edits() {
    use AssignmentMoveFamily::{OptionalRelease, OptionalTransfer};

    static READS: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
    let (binding, mut plan) = fixture_with("optional", |s| {
        s.with_required_entity(|_, row| row == 4)
            .with_entity_order(|_, row| {
                READS[row].fetch_add(1, Ordering::Relaxed);
                if row == 3 {
                    i64::MIN
                } else {
                    0
                }
            })
    });
    plan.values = vec![Some(0), Some(0), Some(2), Some(3), Some(1), None];
    let options = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 16, 0);
    let mut cursor = ScalarAssignmentMoveCursor::new(&binding, &plan, options);
    let mut storage = None;
    for kind in [OptionalRelease, OptionalTransfer] {
        for offset in [0, 1, 4, usize::MAX] {
            let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
            for reads in &READS {
                reads.store(0, Ordering::Relaxed);
            }
            let mut family = cursor
                .open_family_cursor(
                    &binding,
                    &plan,
                    kind,
                    ScalarAssignmentMoveOptions {
                        entity_offset: offset,
                        ..options
                    },
                    &mut || false,
                    &mut work,
                )
                .unwrap();
            let mut expected = [0, 1, 3, 2];
            expected.rotate_left(offset % 4);
            let mut edits = Vec::new();
            while let Some(mov) = next_family_move::<false, _, _>(
                &mut family,
                None,
                &binding,
                &plan,
                &mut cursor.state,
                &mut || false,
            ) {
                edits.push(union_edit_rows(&mov));
            }
            assert_eq!(
                edits,
                expected.map(|row| {
                    let mut edit = vec![(row, None)];
                    if kind == OptionalTransfer {
                        edit.push((5, plan.values[row]));
                    }
                    edit
                })
            );
            assert_eq!(work.meter.pressure_keys, 4);
            let reads = READS.each_ref().map(|n| n.load(Ordering::Relaxed));
            // Transfer targets have their own ordering, independent of source pressure.
            assert_eq!(&reads[..5], &[1, 1, 1, 1, 0]);
            let current = cursor.state.pressure_storage();
            assert!(current.1 >= 4);
            assert_eq!(*storage.get_or_insert(current), current);
        }
    }
}

#[test]
fn reassignment_prioritizes_only_a_vacant_nominated_gap_and_keeps_all_values() {
    let (binding, mut plan) = fixture_with("allocation", |s| {
        s.with_sequence_key(|_: &Plan, row, _| Some(if row == 2 { 4 } else { row }))
    });
    let opts = ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 64, 0);
    for (occupied, nominate, expected) in [
        (false, false, [0, 1, 2]),
        (false, true, [2, 0, 1]),
        (true, true, [0, 1, 2]),
    ] {
        plan.values[2] = occupied.then_some(2);
        let mut state = ScalarAssignmentState::new(&binding, &plan);
        state.guide_penalties = true;
        if nominate {
            let mut members = vec![
                SequenceMember {
                    group_start: 0,
                    row: 3,
                    point: 3,
                },
                SequenceMember {
                    group_start: 0,
                    row: 5,
                    point: 5,
                },
            ];
            if occupied {
                members.push(SequenceMember {
                    group_start: 0,
                    row: 2,
                    point: 4,
                });
            }
            state.target_sequence(&mut members);
            assert_eq!(state.sequence_target, Some(2));
        }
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
        // Zero has fewer alternatives than one, despite carrying more load.
        assert!(cursor.value_degrees[&0] < cursor.value_degrees[&1]);
        let mut targets = vec![];
        while let Some(candidate) =
            cursor.next(&binding, &plan, &mut state, &mut vec![], &mut || false)
        {
            let edit = &candidate.edits()[0];
            if edit.entity_index == 4 {
                targets.push(edit.to_value.unwrap());
            }
        }
        assert_eq!(targets, expected);
    }
}
