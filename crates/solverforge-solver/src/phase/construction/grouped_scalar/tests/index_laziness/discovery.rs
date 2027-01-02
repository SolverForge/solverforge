use super::*;
use crate::phase::construction::grouped_scalar::FAMILY_COUNT;
use crate::stats::choice::{Ledger, Trial};

fn cursor<'a>(
    binding: &'a ScalarAssignmentBinding<Plan>,
    plan: &Plan,
    family: AssignmentMoveFamily,
) -> ScalarAssignmentMoveCursor<'a, Plan> {
    let options =
        ScalarAssignmentMoveOptions::for_selector(ScalarGroupLimits::new(), None, usize::MAX, 0);
    ScalarAssignmentMoveCursor::from_family_range_with_state(
        options,
        family,
        family,
        false,
        ScalarAssignmentState::new(binding, plan),
    )
}

#[test]
fn last_interval_poll_resumes_the_discovered_allocation_and_turn() {
    let (binding, mut plan) = fixture("interval");
    plan.values = (0..512).map(|row| Some(row % 2)).collect();
    let open = || {
        let mut stream = cursor(&binding, &plan, AssignmentMoveFamily::ValueLongWindowSwap)
            .with_interval_prefixes(true);
        stream.options.max_rematch_size = plan.values.len();
        stream
    };
    let mut total = 0;
    let expected = open()
        .pull_family(
            &binding,
            &plan,
            &mut || {
                total += 1;
                false
            },
            &mut (),
        )
        .unwrap();
    assert!(expected.edits().len() >= crate::phase::control::GENERATION_POLL_INTERVAL);
    let mut stream = open();
    let mut polls = 0;
    assert!(stream
        .pull_family(
            &binding,
            &plan,
            &mut || {
                polls += 1;
                polls == total
            },
            &mut ()
        )
        .is_none());
    let storage = stream.pending.as_ref().unwrap().0.edits().as_ptr();
    assert_eq!(stream.retry_slot, Some(0));
    assert_eq!(stream.yielded, 0);
    let resumed = stream
        .pull_family(&binding, &plan, &mut || false, &mut ())
        .unwrap();
    assert_eq!(resumed.edits().as_ptr(), storage);
    assert_eq!(resumed.prefix_ends(), expected.prefix_ends());
    assert_eq!(
        normalized_move_key(&resumed),
        normalized_move_key(&expected)
    );
    assert_eq!(stream.yielded, 1);
}

#[test]
fn failed_discovery_charges_only_actual_domain_and_legality_reads() {
    use AssignmentMoveFamily::*;
    static DOMAINS: AtomicUsize = AtomicUsize::new(0);
    static LEGAL: AtomicUsize = AtomicUsize::new(0);
    let slot = ScalarVariableSlot::new(
        0,
        0,
        "Row",
        |plan: &Plan| plan.values.len(),
        "value",
        |plan, row, _| plan.values[row],
        |plan, row, _, value| plan.values[row] = value,
        ValueSource::EntitySlice {
            values_for_entity: |_, _, _| {
                LEGAL.fetch_add(1, Ordering::Relaxed);
                &[0, 1]
            },
        },
        true,
    )
    .with_candidate_values(|_, row, _| {
        DOMAINS.fetch_add(1, Ordering::Relaxed);
        if row == 0 {
            &[]
        } else {
            &[9]
        }
    });
    let spec = ScalarGroup::assignment("reads", ScalarTarget::from_descriptor_index(0, "value"))
        .with_sequence_key(|_: &Plan, _, _| Some(0))
        .with_position_key(|_, row| row as i64);
    let ScalarGroupBindingKind::Assignment(binding) =
        bind_scalar_groups(vec![spec], &[slot]).remove(0).kind
    else {
        panic!()
    };
    for (family, values, domains, checks) in [
        (OptionalAssign, [None, None], 2, 1),
        // Both left rows are loaded, but only the first has a right partner.
        (PairedReassignment, [Some(0), Some(1)], 3, 0),
        (SequenceWindow, [Some(0), Some(0)], 0, 0),
        (SequenceWindow, [Some(0), Some(9)], 0, 1),
        (Rematch, [Some(9), Some(0)], 0, 2),
        (Swap, [Some(0), Some(9)], 0, 1),
    ] {
        let plan = Plan {
            values: values.into(),
            score: None,
        };
        let mut stream = cursor(&binding, &plan, family);
        let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
        assert!(stream
            .pull_family(&binding, &plan, &mut || false, &mut work)
            .is_none());
        work.attempt(0, 0, false, false);
        work.consume(0, Trial::Unscored);
        let row = &work.report.nodes[0][1 + family as usize];
        assert_eq!(row.failed, 1);
        assert_eq!(DOMAINS.swap(0, Ordering::Relaxed), domains, "{family:?}");
        assert_eq!(LEGAL.swap(0, Ordering::Relaxed), checks, "{family:?}");
        assert_eq!(row.work.probes, (domains + checks) as u128, "{family:?}");
        assert_eq!(row.work.probes, work.meter.probes);
    }
}

#[test]
fn interrupted_pair_discovery_charges_only_visited_checks_and_resumes() {
    let (binding, mut plan) = fixture_with("interrupted", |spec| {
        spec.with_position_key(|_, row| row as i64)
    });
    let chunk = crate::phase::control::GENERATION_POLL_INTERVAL;
    plan.values = vec![Some(9); chunk + 1];
    plan.values[0] = Some(0);
    let family = AssignmentMoveFamily::Swap;
    let mut stream = cursor(&binding, &plan, family);
    let mut work = Ledger::new(vec![vec![FAMILY_COUNT]], 1);
    stream.family_slots[0].cursor = stream
        .open_family_cursor(
            &binding,
            &plan,
            family,
            stream.options,
            &mut || false,
            &mut (),
        )
        .unwrap();
    let mut polls = 0;
    assert!(stream
        .pull_family(
            &binding,
            &plan,
            &mut || {
                polls += 1;
                polls == 3 // turn, dispatch, first scan boundary
            },
            &mut work
        )
        .is_none());
    assert!(!stream.family_slots[0].exhausted);
    assert_eq!(work.meter.probes, (chunk - 1) as u128);
    assert!(stream
        .pull_family(&binding, &plan, &mut || false, &mut work)
        .is_none());
    assert!(stream.family_slots[0].exhausted);
    assert_eq!(work.meter.probes, chunk as u128);
}
