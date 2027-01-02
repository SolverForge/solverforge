use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarGroupBindingKind, ScalarVariableSlot, ValueSource};
use crate::planning::scalar::target::ScalarTarget;
use crate::planning::ScalarGroup;

const WIDTH: usize = 2 * GENERATION_POLL_INTERVAL;

struct Plan(Vec<Option<usize>>);

fn binding(rule: bool) -> ScalarAssignmentBinding<Plan> {
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.0.len(),
        "value",
        |plan, row, _| plan.0[row],
        |plan, row, _, value| plan.0[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| &[0],
        },
        true,
    )
    .with_candidate_values(|_, _, _| &[0]);
    let mut spec =
        ScalarGroup::assignment("blockers", ScalarTarget::from_descriptor_index(0, "value"))
            .with_required_entity(|_: &Plan, row| row == WIDTH)
            .with_capacity_key(|_, _, value| Some(value));
    if rule {
        spec = spec
            .with_sequence_key(|_, row, _| Some(usize::from(row == WIDTH)))
            .with_assignment_rule(|_, _, _, _, _| false);
    }
    let ScalarGroupBindingKind::Assignment(group) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!("expected assignment");
    };
    group
}

#[test]
fn large_blocker_sort_and_dedup_stop_and_retry_exactly() {
    let mut plan = Plan(vec![Some(0); WIDTH]);
    plan.0.push(None);
    let expected = (0..WIDTH).collect::<Vec<_>>();
    for rule in [false, true] {
        let group = binding(rule);
        let state = ScalarAssignmentState::new(&group, &plan);
        let mut overlay = AssignmentPathOverlay::default();
        let mut blockers = Vec::new();
        let mut run = |stop_at, rows: &mut Vec<usize>| {
            let mut polls = 0;
            let mut stop = || {
                polls += 1;
                polls == stop_at
            };
            let mut scan = Scan::<_, GENERATION_POLL_INTERVAL>::new(&mut stop);
            let verdict = overlay.blockers(&state, &group, &plan, WIDTH, 0, rows, &mut scan);
            assert_eq!(scan.cancelled, verdict.is_none());
            (verdict, polls)
        };
        let baseline = run(0, &mut blockers);
        assert_eq!(baseline.0, Some(!rule));
        assert_eq!(blockers, expected);

        // Each populated bucket consumes exactly WIDTH row polls. Stop inside
        // the heap, after its first batch, before any duplicates are removed.
        let sort_stop = (1 + usize::from(rule)) * (WIDTH / GENERATION_POLL_INTERVAL) + 2;
        assert_eq!(run(sort_stop, &mut blockers), (None, sort_stop));
        assert!(!blockers.is_sorted());
        assert_eq!(run(0, &mut blockers), baseline);
        assert_eq!(blockers, expected);

        if rule {
            // Every capacity occupant also failed the rule. The last poll
            // must catch a compacted prefix with duplicates still ahead.
            let last = baseline.1;
            assert_eq!(run(last, &mut blockers), (None, last));
            assert_eq!(&blockers[..WIDTH / 2], &expected[..WIDTH / 2]);
            assert_eq!(&blockers[2 * WIDTH - 2..], &[WIDTH - 1; 2]);
            assert_eq!(run(0, &mut blockers), baseline);
            assert_eq!(blockers, expected);
        }
    }
}
