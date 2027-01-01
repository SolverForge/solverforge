use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::{ScalarGroup, ScalarGroupLimits};
use std::collections::BTreeMap;

struct Plan(Vec<usize>);

fn sequence(row: usize) -> Option<usize> {
    let key = row / 3;
    (key != 0).then_some(key)
}

#[test]
fn interrupted_pair_order_retries_with_exact_seeded_windows_and_buckets() {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.0.len(),
        "value",
        |plan, row, _| Some(plan.0[row]),
        |plan, row, _, value| plan.0[row] = value.unwrap(),
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0, 1, 2],
        },
        true,
    );
    let spec = ScalarGroup::assignment("pairs", ScalarTarget::from_descriptor_index(0, "value"))
        .with_sequence_key(|_, row, _| sequence(row))
        .with_position_key(|_, row| (row % 17) as i64)
        .with_entity_order(|_, row| -(row as i64));
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!()
    };
    let size = 12 * GENERATION_POLL_INTERVAL;
    let plan = Plan((0..size).map(|row| row % 3).collect());
    let mut state = ScalarAssignmentState::new(&group, &plan);
    let mut expected = (0..size)
        .map(|row| ((row % 17) as i64, sequence(row), row, plan.0[row]))
        .collect::<Vec<_>>();
    expected.sort_unstable();
    let mut buckets = BTreeMap::<_, Vec<usize>>::new();
    for row in 0..size {
        buckets.entry(sequence(row)).or_default().push(row);
    }
    let mut groups: Vec<_> = buckets.into_values().collect();
    let offset = usize::MAX - 1;
    let opts =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, 32, offset);
    expected.rotate_left(offset % size);
    for rows in &mut groups {
        rows.sort_by_key(|&row| (row % 17, std::cmp::Reverse(row)));
        rows.rotate_left(offset % 3);
    }
    let count = groups.len();
    groups.rotate_left(offset % count);

    // Warm the shared position cache so the stop hits pair ordering itself.
    state
        .position_order(&group, &plan, opts, &mut || false)
        .unwrap();
    let scans = size.div_ceil(GENERATION_POLL_INTERVAL);
    for cutoff in [2, scans + 32] {
        let mut polls = 0;
        let mut stop = || {
            polls += 1;
            polls == cutoff
        };
        assert!(
            PairWindowCursor::sequence_window(&group, &plan, &state, opts, &mut stop).is_none()
        );
        assert_eq!(polls, cutoff);
        let retry =
            PairWindowCursor::sequence_window(&group, &plan, &state, opts, &mut || false).unwrap();
        assert_eq!(retry.assigned, expected);

        let mut polls = 0;
        let interrupted = PairWindowCursor::rematch(&group, &plan, &mut state, opts, &mut || {
            polls += 1;
            polls == cutoff
        });
        assert!(interrupted.is_none());
        assert_eq!(polls, cutoff);
        let retry =
            PairWindowCursor::rematch(&group, &plan, &mut state, opts, &mut || false).unwrap();
        assert_eq!(retry.groups, groups);
    }
}
