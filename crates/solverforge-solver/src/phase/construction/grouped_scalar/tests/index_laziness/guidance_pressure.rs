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
