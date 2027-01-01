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
