use super::super::productivity::Productivity;

#[test]
fn equal_shares_reverse_then_return_to_base_across_step_lengths() {
    use super::{CandidateId, MoveStreamContext, UnionScheduler, UnionSelectionOrder};
    use crate::stats::choice::{Ledger, Trial};

    for (step, exhaust) in [(1, false), (16, false), (16, true)] {
        let mut work = Ledger::new(vec![vec![0, 0]], 1);
        work.protect_effects = true;
        let mut union = UnionScheduler::new(
            2,
            UnionSelectionOrder::StratifiedRandom,
            MoveStreamContext::default(),
            vec![u64::MAX; 2],
        );
        union.activate(0, &mut work);
        for window in 0..26 {
            // Exactly one credited winner per productive window, regardless
            // of how many steps it takes to consume the sixteen candidates.
            let target = match window {
                0..4 => Some(0),
                4..8 => Some(1),
                _ => None,
            };
            let mut visits = [0; 2];
            let mut credited = false;
            let mut retired = false;
            for start in (0..16).step_by(step) {
                work.start_step();
                let mut winner = None;
                for id in start..start + step {
                    let (lane, _) = union
                        .next_observed(2, 0, &mut work, |lane, _| {
                            if exhaust && window == 3 && id >= 8 && lane == 1 {
                                assert!(!retired);
                                retired = true;
                                return None;
                            }
                            Some(CandidateId::new(id))
                        })
                        .unwrap();
                    visits[lane] += 1;
                    if !credited && winner.is_none() && target == Some(lane) {
                        work.consume(0, Trial::Retain(id));
                        winner = Some(id);
                    } else {
                        work.consume(0, Trial::Reject);
                    }
                }
                if let Some(id) = winner {
                    work.commit(id, None, |_, lane, counts| {
                        assert_eq!(Some(lane), target);
                        counts.direct_gain += 1;
                    });
                    credited = true;
                }
                let policy = work.policies[0].as_mut().unwrap();
                assert_eq!(policy.finish(), start + step == 16);
            }
            assert_eq!(retired, exhaust && window == 3);
            assert_eq!(credited, target.is_some());
            assert!(visits.iter().all(|&n| n > 0));
            let policy = work.policies[0].as_ref().unwrap();
            assert_eq!(policy.failures, 0);
            let weights = policy.weights();
            let (a, b) = (u128::from(weights[0]), u128::from(weights[1]));
            // Equal bases and multipliers in [1/2, 2] imply at most 4:1.
            assert!(a > 0 && b > 0 && a <= 4 * b && b <= 4 * a);
            match window {
                0..4 => assert!(a > b),
                7 => assert!(b > a && visits[1] > visits[0]),
                // Four unit gains leave 1.875 in Q16: one tick after
                // sixteen dry windows, none after the seventeenth.
                23 => assert!(b > a),
                24 => assert_eq!(weights, [u64::MAX; 2]),
                25 => assert_eq!(visits, [8, 8]),
                _ => {}
            }
            if window == 2 {
                assert!(visits[0] > visits[1]);
            }
        }
    }
}

#[test]
fn smallest_shift_rechecks_the_rounded_sum_in_both_orders() {
    for side in 0..2 {
        let mut base = vec![u64::MAX, u64::MAX - 1, 1, 0];
        base.swap(0, side);
        let mut policy = Productivity::new(base, side, 1);
        for lane in 0..3 {
            policy.observe(lane, 8, 24);
            policy.reward(lane, 1);
        }
        assert!(policy.finish());
        // Equal rates cancel exactly. One shift rounds the first pair to
        // 2^63 and 2^63 - 1, but preserving the last positive lane adds one.
        // At two shifts the half-unit tie rounds up, regardless of lane order.
        assert_eq!(policy.weights(), [1 << 62, 1 << 62, 1, 0]);
        assert_eq!(policy.failures, 0);
    }
}

#[test]
fn aggregate_overflow_discards_history_and_the_damaged_window() {
    for side in 0..2 {
        let mut policy = Productivity::equal(2, side);
        for lane in 0..2 {
            policy.observe(lane, 8, 24);
        }
        policy.reward(side, 4);
        assert!(policy.finish());
        assert_eq!(policy.weights()[side], 3);
        policy.restart();

        // Each cost fits Q16 separately, but their sum does not.
        for lane in 0..2 {
            policy.observe(lane, 8, 1 << 111);
        }
        policy.reward(side, 4);
        assert!(policy.finish());
        assert_eq!(policy.failures, 1);
        assert_eq!(policy.weights(), [1, 1]);
        policy.restart();

        for lane in 0..2 {
            policy.observe(lane, 8, 24);
        }
        policy.reward(side ^ 1, 1);
        assert!(policy.finish());
        assert_eq!(policy.weights()[side ^ 1], 3);
        assert_eq!(policy.failures, 1);
    }
}
