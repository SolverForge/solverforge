use super::{Cost, Counts, Ledger, Observe, Trial};
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use solverforge_config::UnionSelectionOrder;

#[test]
fn nested_failed_pulls_and_accepted_losers_survive_terminal_drain() {
    let sequential = || {
        UnionScheduler::new(
            2,
            UnionSelectionOrder::Sequential,
            MoveStreamContext::default(),
            vec![1, 1],
        )
    };
    for winner in [1, 2] {
        let mut ledger = Ledger::new(vec![vec![0, 0], vec![0, 0]], 3);
        let mut root = sequential();
        let mut inner = sequential();
        let mut leaves = [0, 1, 2].map(|i| Some(CandidateId::new(i)));
        let mut pull = |leaf: usize, w: &mut Ledger| {
            w.meter.probes += [1_u128, 3, 5][leaf];
            leaves[leaf].take()
        };
        // Both inner lanes exhaust before the root's sibling yields. Its own
        // failed pull has no following candidate to carry it into consumption.
        for slot in 0..=3 {
            ledger.slot(slot);
            let next = root.next_observed(2, 1, &mut ledger, |lane, w| {
                if lane == 0 {
                    inner.next_observed(2, 0, w, &mut pull).map(|(_, id)| id)
                } else {
                    pull(2, w)
                }
            });
            assert_eq!(next.map(|(_, id)| id.index()), (slot < 3).then_some(slot));
        }
        for slot in 0..3 {
            ledger.trial(slot, 1, true);
            let trial = if slot <= winner {
                Trial::Retain(slot)
            } else {
                Trial::Accepted
            };
            ledger.consume(slot, trial);
        }
        ledger.close_window(true);
        ledger.commit(winner, None, |_, _, counts| counts.direct_gain += 7);
        let report = ledger.into_report();
        assert_eq!(report.commits, 1);
        let expected = |accepted: u64, probes, won| Counts {
            attempts: accepted + 1,
            failed: 1,
            evaluated: accepted,
            accepted,
            committed: u64::from(won),
            direct_gain: if won { 7 } else { 0 },
            work: Cost {
                probes,
                endpoints: accepted.into(),
                scores: accepted.into(),
                undos: accepted.into(),
                ..Cost::default()
            },
            ..Counts::default()
        };
        assert_eq!(report.nodes[0][0], expected(1, 2, false));
        assert_eq!(report.nodes[0][1], expected(1, 6, winner == 1));
        assert_eq!(report.nodes[1][0], expected(2, 8, winner == 1));
        assert_eq!(report.nodes[1][1], expected(1, 10, winner == 2));
    }
}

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
fn discarded_trial_charges_only_yielding_edges_and_never_the_next_turn() {
    let mut ledger = Ledger::new(vec![vec![0, 0], vec![0]], 1);
    ledger.attempt(0, 0, false, false);
    ledger.attempt(0, 1, true, false);
    ledger.attempt(1, 0, true, false);
    ledger.meter.probes = 7;
    ledger.charge(0, 1, Cost::default());
    ledger.repair(0, 3, 5);
    ledger.trial(0, 2, true);
    ledger.interrupt_before_trial(0);
    ledger.close_window(false);
    ledger.start_step();
    ledger.attempt(0, 0, true, false);
    ledger.trial(0, 1, true);
    ledger.consume(0, Trial::Reject);
    let rows = ledger.into_report().nodes;
    assert_eq!(rows[0][0].speculative_work, Cost::default());
    assert_eq!(
        rows[0][0].work,
        Cost {
            endpoints: 1,
            scores: 1,
            undos: 1,
            ..Cost::default()
        }
    );
    assert_eq!(
        rows[0][1].work,
        Cost {
            probes: 7,
            ..Cost::default()
        }
    );
    assert_eq!(rows[1][0].work, Cost::default());
    for row in [&rows[0][1], &rows[1][0]] {
        assert_eq!(
            row.speculative_work,
            Cost {
                probes: 3,
                endpoints: 2,
                scores: 6,
                undos: 1,
                ..Cost::default()
            }
        );
        assert_eq!((row.attempts, row.speculative, row.evaluated), (1, 0, 0));
    }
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
