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

fn opening_cost_turns(
    context: MoveStreamContext,
    initial: usize,
    contexts: [usize; 8],
    pooled: bool,
) -> [[usize; 16]; 8] {
    let mut work = Ledger::new(vec![vec![0, 0]], 1);
    work.protect_effects = true;
    let mut inactive = None;
    let mut active = 0;
    let mut histories = [[0u128; 2]; 2];
    let mut visits = [[0; 16]; 8];
    for (regime, sequence) in contexts.into_iter().zip(&mut visits) {
        let expensive = initial ^ regime;
        // Keep the occurrence, seed and observations fixed. Only the pooled
        // control carries the other regime's work and fairness debt forward.
        if !pooled && regime != active {
            std::mem::swap(&mut work.policies[0], &mut inactive);
            active = regime;
        }
        let mut union = UnionScheduler::new(
            2,
            UnionSelectionOrder::StratifiedRandom,
            context,
            vec![1, 1],
        );
        union.activate(0, &mut work);
        let mut turns = [0u128; 2];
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
                sequence[target * 8 + id] = lane;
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
        let history = &mut histories[active];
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
}

#[test]
fn reversing_only_opening_cost_redirects_consumed_turns_at_equal_gain() {
    let regimes = [0, 0, 1, 1, 1, 0, 0, 1];
    for seed in 0..16 {
        for initial in 0..2 {
            let context = MoveStreamContext::new(0, seed, None);
            let pooled = opening_cost_turns(context, initial, regimes, true);
            let separate = opening_cost_turns(context, initial, regimes, false);
            let uninterrupted =
                [0, 1].map(|i| opening_cost_turns(context, initial ^ i, [0; 8], true));
            // Neither the reversal nor the return may reset a saved cursor.
            let mut next = [0; 2];
            for (window, regime) in regimes.into_iter().enumerate() {
                assert_eq!(separate[window], uninterrupted[regime][next[regime]]);
                next[regime] += 1;
            }
            assert_eq!(pooled[..3], uninterrupted[0][..3]);
            let count = |turns: &[usize; 16]| turns.iter().filter(|&&i| i == initial).count();
            assert!(count(&pooled[1]) < 8);
            assert!(count(&pooled[4]) > 8);
            // At re-entry the pooled scheduler still prefers the now costly
            // lane. The saved schedule favors the cheap lane immediately.
            assert!(count(&pooled[5]) > 8);
            assert!(count(&separate[5]) < 8);
            assert!(count(&pooled[7]) < 8);
            assert!(count(&separate[7]) > 8);
        }
    }
}
