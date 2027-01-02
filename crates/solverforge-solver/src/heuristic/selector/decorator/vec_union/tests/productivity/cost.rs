use super::super::{CandidateId, MoveStreamContext, UnionScheduler, UnionSelectionOrder};
use super::{oracle, Productivity};
use crate::stats::choice::{Ledger, Trial};

#[test]
fn equal_yield_favors_cheaper_child_and_reward_shift_recovers() {
    let mut p = Productivity::new(vec![1, 1], 0, 1);
    p.observe(0, 16, 16);
    assert!(!p.finish());
    p.observe(1, 8, 96);
    for i in 0..2 {
        p.reward(i, 4);
    }
    assert!(p.finish());
    assert!(p.weights()[0] > p.weights()[1]);
    for _ in 0..8 {
        for i in 0..2 {
            p.observe(i, 8, 24);
        }
        p.reward(1, 4);
        assert!(p.finish());
    }
    assert!(p.weights()[0] < p.weights()[1]);
}

#[test]
fn reversing_only_opening_cost_redirects_consumed_turns_at_equal_gain() {
    for seed in 0..16 {
        for initial in 0..2 {
            let run = |reverse: bool| {
                let mut work = Ledger::new(vec![vec![0, 0]], 1);
                work.protect_effects = true;
                let mut union = UnionScheduler::new(
                    2,
                    UnionSelectionOrder::StratifiedRandom,
                    MoveStreamContext::new(0, seed, None),
                    vec![1, 1],
                );
                union.activate(0, &mut work);
                let mut history = [0u128; 2];
                let mut visits = [[0u128; 2]; 5];
                for (window, turns) in visits.iter_mut().enumerate() {
                    let expensive = initial ^ usize::from(reverse && window >= 2);
                    // Each lane wins exactly once. Only the first pull of the
                    // broad lane in each opening pays for building its index.
                    for target in 0..2 {
                        work.start_step();
                        let mut opened = false;
                        let mut winner = None;
                        for id in 0..8 {
                            let (lane, _) = union
                                .next_observed(2, 0, &mut work, |lane, ledger| {
                                    if lane == expensive && !opened {
                                        ledger.meter.index_rows += 128;
                                        opened = true;
                                    }
                                    Some(CandidateId::new(id))
                                })
                                .unwrap();
                            turns[lane] += 1;
                            if lane == target && winner.is_none() {
                                winner = Some(id);
                                work.consume(0, Trial::Retain(id));
                            } else {
                                work.consume(0, Trial::Reject);
                            }
                        }
                        assert!(opened);
                        work.commit(winner.unwrap(), None, |_, lane, counts| {
                            assert_eq!(lane, target);
                            counts.direct_gain += 1;
                        });
                        assert_eq!(work.policies[0].as_mut().unwrap().finish(), target == 1);
                    }
                    for lane in 0..2 {
                        history[lane] = history[lane] / 2 + turns[lane] * 65536;
                    }
                    history[expensive] += 256 * 65536;
                    let total = history.iter().sum();
                    let rates = history.map(|cost| oracle(1, cost, 2, total));
                    let weights = work.policies[0].as_ref().unwrap().weights();
                    assert_eq!(
                        u128::from(weights[0]) * rates[1],
                        u128::from(weights[1]) * rates[0]
                    );
                }
                visits
            };
            let unchanged = run(false);
            let reversed = run(true);
            assert_eq!(unchanged[..3], reversed[..3]);
            assert!(unchanged[4][initial] < unchanged[4][initial ^ 1]);
            assert!(reversed[4][initial] > reversed[4][initial ^ 1]);
        }
    }
}
