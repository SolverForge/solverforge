use super::*;

type Edit = (usize, Option<usize>);
pub(super) const DOMAIN: [Option<usize>; 4] = [None, Some(0), Some(1), Some(2)];

fn pairs() -> impl Iterator<Item = [Edit; 2]> {
    (0..4).flat_map(|a| {
        (a + 1..4).flat_map(move |b| {
            DOMAIN
                .into_iter()
                .flat_map(move |x| DOMAIN.map(|y| [(a, x), (b, y)]))
        })
    })
}

// At epoch zero every row is optional. Only equal values in the same
// residue class compete, and a pre-existing conflict elsewhere is unrelated.
fn check_legal_edits(plan: &Plan, stage: &str, mut feasible: impl FnMut(&[Edit]) -> bool) {
    let mut check = |edits: &[Edit]| {
        let mut after = [None; 4];
        after.copy_from_slice(&plan.values);
        for &(row, value) in edits {
            after[row] = value;
        }
        let legal = edits.iter().all(|&(row, value)| {
            value.is_none()
                || !after
                    .iter()
                    .enumerate()
                    .any(|(peer, &other)| peer != row && peer % 3 == row % 3 && other == value)
        });
        assert_eq!(
            feasible(edits),
            legal,
            "{stage}: {:?} {edits:?}",
            plan.values
        );
    };
    for (row, &old) in plan.values.iter().enumerate() {
        for value in DOMAIN {
            if value != old {
                check(&[(row, value)]);
            }
        }
    }
    for edits in pairs() {
        if edits.iter().all(|&(row, value)| plan.values[row] != value) {
            check(&edits);
        }
    }
}

fn check_path(
    overlay: &mut AssignmentPathOverlay,
    state: &ScalarAssignmentState,
    group: &ScalarAssignmentBinding<Plan>,
    plan: &Plan,
    stage: &str,
) {
    let mut blockers = Vec::new();
    check_legal_edits(plan, stage, |next| {
        let mark = overlay.checkpoint();
        // Remove both departures first so a simultaneous swap can succeed.
        for &(row, _) in next {
            overlay.set_value(state, row, None);
        }
        let legal = next.iter().all(|&(row, value)| {
            let Some(v) = value else { return true };
            if !overlay
                .blockers(state, group, plan, row, v, &mut blockers, &mut || false)
                .unwrap()
                || !blockers.is_empty()
            {
                return false;
            }
            overlay.set_value(state, row, value);
            true
        });
        overlay.rollback(mark);
        legal
    });
}

pub(super) fn exercise(group: &ScalarAssignmentBinding<Plan>, plan: &mut Plan) {
    let mut state = ScalarAssignmentState::new(group, plan);
    let before = state.index_snapshot();
    let mut overlay = AssignmentPathOverlay::default();
    for edits in pairs() {
        let old = edits.map(|(row, _)| (row, plan.values[row]));
        let root = overlay.checkpoint();
        for (row, v) in edits {
            overlay.set_value(&state, row, v);
            plan.values[row] = v;
        }
        for (i, &v) in plan.values.iter().enumerate() {
            assert_eq!(overlay.current_value(&state, i), v);
        }
        check_path(&mut overlay, &state, group, plan, "trial");
        overlay.rollback(root);
        for (row, v) in old {
            plan.values[row] = v;
            assert_eq!(overlay.current_value(&state, row), v);
        }
        assert_eq!(state.index_snapshot(), before);
        check_path(&mut overlay, &state, group, plan, "undo");
        for (row, v) in edits {
            plan.values[row] = v;
        }
        state.refresh_rows(group, plan, edits, false);
        check_legal_edits(plan, "commit", |next| {
            state.assignment_feasible_after_edits(group, plan, next)
        });
        for value in 0..3 {
            for bucket in 0..3 {
                let expected = (0..4).filter(|&j| j % 3 == bucket && plan.values[j] == Some(value));
                assert!(state
                    .capacity_occupants(bucket * 3 + value)
                    .iter()
                    .copied()
                    .eq(expected));
            }
            for (i, &v) in plan.values.iter().enumerate() {
                let expected = (v == Some(value)).then_some(i);
                assert_eq!(state.sequence_members(value, i), expected.as_slice());
            }
        }
        for (row, v) in old {
            plan.values[row] = v;
        }
        state.refresh_rows(group, plan, old, false);
        assert_eq!(state.index_snapshot(), before);
    }
}
