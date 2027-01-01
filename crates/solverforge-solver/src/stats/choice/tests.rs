use super::{Cost, Counts, Ledger, Observe, Trial};
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use solverforge_config::UnionSelectionOrder;

#[test]
fn disabled_observation_keeps_candidate_ids_one_word() {
    assert_eq!(size_of::<CandidateId>(), size_of::<usize>());
    let mut observer = ();
    assert!(observer.ledger().is_none());
    assert!(observer.meter().is_none());
    let mut traced = Ledger::for_search(vec![vec![0, 2]], 1, false);
    traced.start_step();
    assert_eq!(traced.report.nodes[0].len(), 4);
    assert_eq!(traced.policies.capacity(), 0);
    assert_eq!(traced.sequences.capacity(), 0);
}

#[test]
fn failed_pull_costs_work_once_across_deferred_resume() {
    let mut ledger = Ledger::new(vec![vec![0, 0]], 1);
    ledger.protect_effects = true;
    let mut union = UnionScheduler::new(
        2,
        UnionSelectionOrder::Sequential,
        MoveStreamContext::default(),
        vec![1, 1],
    );
    ledger.slot(1);
    assert!(union
        .next_observed(2, 0, &mut ledger, |lane, w| {
            assert_eq!(lane, 0);
            w.meter.opens += 1;
            assert!(w.defer_effect());
            None
        })
        .is_none());
    ledger.close_window(false);
    assert_eq!(ledger.report.nodes[0][0], Counts::default());

    let id = CandidateId::new(7);
    let result = union.next_observed(2, 0, &mut ledger, |lane, w| {
        if lane == 0 {
            w.meter.probes += 3;
            None
        } else {
            Some(id)
        }
    });
    assert_eq!(result, Some((1, id)));
    ledger.trial(0, 2, true);
    ledger.consume(0, Trial::Retain(id.index()));
    ledger.close_window(false);
    ledger.commit(id.index(), None, |_, _, _| {});
    assert_eq!(
        ledger.report.nodes[0][0],
        Counts {
            attempts: 1,
            failed: 1,
            work: Cost {
                opens: 1,
                probes: 3,
                ..Cost::default()
            },
            ..Counts::default()
        }
    );
    let winner = &ledger.report.nodes[0][1];
    assert_eq!(winner.committed, 1);
    assert_eq!(
        winner.work,
        Cost {
            endpoints: 2,
            scores: 1,
            undos: 1,
            ..Cost::default()
        }
    );
}
