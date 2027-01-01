use super::super::productivity::Productivity;

#[test]
fn redirect_agrees_with_a_frozen_scheduler_and_ignores_speculation() {
    for offset in 0..2 {
        for rewarded in [None, Some(0), Some(1)] {
            let mut observed = Productivity::new(vec![1, 1], offset, 1);
            let mut frozen = Productivity::new(vec![1, 1], offset, 1);
            for _ in 0..16 {
                let lane = observed.reserve().unwrap();
                assert_eq!(frozen.reserve(), Some(lane));
                frozen.consume(lane, true);
                observed.consume(lane, true);
                observed.observe(lane, 1, 1);
            }
            if let Some(lane) = rewarded {
                observed.reward(lane, 1);
            }
            assert!(observed.finish_observed(true));
            observed.restart();
            frozen.restart();
            for _ in 0..32 {
                assert!(observed.reserve().is_some());
            }
            assert!(observed.redirect().is_none());
            observed.restart();
            let mut different = false;
            for attempt in 17..=32 {
                let lane = observed.reserve().unwrap();
                let old = frozen.reserve().unwrap();
                observed.consume(lane, true);
                frozen.consume(old, true);
                if !different && lane != old {
                    let (actual, event) = observed.redirect().unwrap();
                    assert_eq!((actual, event.previous_lane), (lane, old));
                    assert_eq!((event.updated_after, event.attempt), (16, attempt));
                    different = true;
                } else {
                    assert!(observed.redirect().is_none());
                }
            }
            assert_eq!(different, rewarded.is_some());
        }
    }
}

#[test]
fn learning_survives_cursor_close() {
    for side in 0..2 {
        for seed in 0..256 {
            let mut policy = Productivity::new(vec![1, 1], seed % 2, 1);
            for i in 0..2 {
                for child in 0..2 {
                    policy.observe(child, 8, 24);
                }
                policy.reward(side ^ i, [1, 4][i]);
                assert!(policy.finish());
            }
            assert_eq!(policy.weights()[side], 20025);
            assert_eq!(policy.weights()[side ^ 1], 45511);
            let mut turns = [0; 2];
            for _ in 0..16 {
                let child = policy.reserve().unwrap();
                turns[child] += 1;
                policy.consume(child, true);
                policy.restart();
            }
            assert_eq!(turns[side], 5);
        }
    }
}

#[test]
fn short_steps_do_not_starve() {
    let mut policy = Productivity::new(vec![u64::MAX - 2, 0, 1, 1], 1, 3);
    let mut age = [0; 4];
    for _ in 0..10000 {
        let i = policy.reserve().unwrap();
        assert_ne!(i, 1);
        policy.consume(i, true);
        policy.restart();
        for j in [0, 2, 3] {
            age[j] = if i == j { 0 } else { age[j] + 1 };
            assert!(age[j] < 15);
        }
    }
}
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
fn debt_remainders_follow_seeded_order_after_exhaustion() {
    // Reverse the physical layout but keep the same seeded visit order.
    // Removing and restoring lanes must not distinguish these two cursors.
    for size in 3..=11 {
        for offset in 0..size {
            let weights = 1..=size as u64;
            let mut a = Productivity::new(weights.collect(), offset, 1);
            let mut b = Productivity::new(
                (1..=size as u64).rev().collect(),
                size - 1 - offset,
                size - 1,
            );
            for round in 0..64 {
                a.restart();
                b.restart();
                for turn in 0..size {
                    let Some(i) = a.reserve() else {
                        assert_eq!(b.reserve(), None);
                        break;
                    };
                    let j = size - 1 - i;
                    assert_eq!(b.reserve(), Some(j), "{size} {offset} {round} {turn}");
                    let yielded = (round + turn) % 3 != 0;
                    if !yielded {
                        a.exhausted(i);
                        b.exhausted(j);
                    }
                    a.consume(i, yielded);
                    b.consume(j, yielded);
                }
            }
        }
    }
}

#[test]
fn exhaustion_keeps_fractional_debt_for_surviving_lanes() {
    for scale in [1, 4, u64::MAX / 6] {
        let mut p = Productivity::new(vec![scale, 2 * scale, 3 * scale], 0, 1);
        assert_eq!(p.reserve(), Some(2));
        p.exhausted(2);
        p.consume(2, false);
        // In unscaled units the survivors carry (1, 2). Halving the total
        // and centering gives (-1/4, 1/4). After paying lane 1, the next
        // comparison is (7/4, 5/4), so lane 0 must go next.
        for lane in [1, 0] {
            assert_eq!(p.reserve(), Some(lane));
            p.consume(lane, true);
        }
    }
}

#[test]
fn all_exhausted_terminates_and_discarded_suffix_does_not_age() {
    let mut p = Productivity::new(vec![2, 0, 1], 0, 1);
    let first = p.reserve().unwrap();
    p.exhausted(first);
    let second = p.reserve().unwrap();
    assert_ne!(first, second);
    p.exhausted(second);
    assert_eq!(p.reserve(), None);
    p.restart();
    assert_eq!(p.reserve(), Some(first));
    p.consume(first, true);
    p.restart();
    assert_eq!(p.reserve(), Some(second));
}

#[test]
fn wide_base_preserves_turns_through_exhaustion_and_learning() {
    let mut p = Productivity::new(vec![u64::MAX, 0, u64::MAX, u64::MAX], 0, 1);
    for _ in 0..8 {
        for lane in [0, 2, 3] {
            assert_eq!(p.reserve(), Some(lane));
            p.consume(lane, true);
            p.observe(lane, 1, 1);
        }
    }
    p.reward(3, 5);
    assert!(p.finish_observed(true));
    p.restart();
    assert_eq!(p.reserve(), Some(3));
    p.consume(3, true);
    let (_, event) = p.redirect().unwrap();
    assert_eq!(event.before, (u64::MAX, 3 * u128::from(u64::MAX)));
    p.freeze_shares();
    p.restart();
    for _ in 0..3 {
        let i = p.reserve().unwrap();
        assert_ne!(i, 1);
        p.exhausted(i);
        p.consume(i, false);
    }
    assert_eq!(p.reserve(), None);
}

#[test]
fn weights_do_not_overflow() {
    let base = [u64::MAX - 10, 0, 9];
    let mut p = Productivity::new(base.into(), 1, 1);
    p.observe(0, 8, 1 << 82);
    p.observe(2, 8, 1 << 81);
    p.reward(0, 4);
    assert!(p.finish());
    assert!(p.shifts > 1);
    for i in [0, 2] {
        p.observe(i, 8, 24);
    }
    p.reward(2, 4);
    assert!(p.finish());
    assert_eq!(p.weights()[1], 0);
    assert!(p.weights()[2] > 0);
    assert!(p
        .weights()
        .iter()
        .copied()
        .try_fold(0u64, u64::checked_add)
        .is_some());
    p.observe(0, 8, u128::MAX);
    p.observe(2, 8, 8);
    assert!(p.finish());
    assert_eq!(p.failures, 1);
    assert_eq!(p.weights(), base);
}
// Compare the ratio of reduced weights against the nearest representable
// multiplier, found independently by binary search over half-unit cuts.
fn oracle(g: u128, w: u128, total_g: u128, total_w: u128) -> u128 {
    let mut lo = 32768u128;
    let mut hi = 131072u128;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if (2 * mid + 1) * (2 * w + total_w) * total_g <= 131072 * (2 * g + total_g) * total_w {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

#[test]
fn repeated_normalization_matches_exact_rates_and_recovers() {
    let mut p = Productivity::new(vec![1, 0, 1], 0, 1);
    let mut history = [0u128; 4];
    let mut shifts = 0;
    for window in [
        [1 << 60, 1 << 59, 1 << 64, 1 << 65],
        [3, 5, (1 << 33) + 1, (1 << 34) + 3],
        [1, 0, 1 << 90, 1 << 90],
        [0, 4, 8, 8],
    ] {
        for (i, lane) in [0, 2].into_iter().enumerate() {
            p.observe(lane, 8, window[i + 2]);
            p.reward(lane, window[i]);
        }
        assert!(p.finish());
        let raw: [u128; 4] = std::array::from_fn(|i| history[i] / 2 + window[i] * 65536);
        // Find the least common divisor power directly from the original
        // observations, independently of the scheduler's in-place reductions.
        let (shift, reduced) = (0..128)
            .find_map(|s| {
                let v = raw.map(|x| x >> s);
                ((v[0] + v[1]).max(v[2] + v[3]) < (1u128 << 47)).then_some((s, v))
            })
            .unwrap();
        history = reduced;
        shifts += shift;
        assert_eq!(p.shifts, shifts);
        assert_eq!(p.failures, 0);
        let [a, b, x, y] = history;
        let w = p.weights();
        assert_eq!(w[1], 0);
        if a + b == 0 {
            assert_eq!(w, [1, 0, 1]);
        } else {
            assert_eq!(
                u128::from(w[0]) * oracle(b, y, a + b, x + y),
                u128::from(w[2]) * oracle(a, x, a + b, x + y)
            );
        }
    }
    assert!(p.weights()[2] > p.weights()[0]);
}

#[test]
fn exact_rate_oracle_on_small_windows() {
    for a in 0..=5 {
        for b in 0..=5 {
            for x in 8..=15 {
                for y in 8..=15 {
                    let mut p = Productivity::new(vec![1, 1], 0, 1);
                    p.observe(0, 8, x);
                    p.observe(1, 8, y);
                    p.reward(0, a);
                    p.reward(1, b);
                    assert!(p.finish());
                    let w = p.weights();
                    assert_eq!(
                        u128::from(w[0]) * oracle(b, y, a + b, x + y),
                        u128::from(w[1]) * oracle(a, x, a + b, x + y)
                    );
                }
            }
        }
    }
}
#[test]
fn repair_priority_isolated_across_windows_and_decays_while_inactive() {
    for (old, next) in [
        (Some(2), Some(0)),
        (Some(0), Some(1)),
        (None, Some(0)),
        (Some(1), None),
    ] {
        let mut p = Productivity::new(vec![1, 1], 0, 1);
        let mut settle = |lane, gain, level| {
            p.observe(0, 8, 24);
            p.observe(1, 8, 24);
            p.credit(lane, gain, level);
            assert!(p.finish());
            [p.weights()[0], p.weights()[1]]
        };
        assert_eq!(settle(0, 16, old), [3, 1]);
        assert_eq!(settle(1, 1, next), [1, 3]);
        // 16 halves twice while switching away and back. The newly
        // earned four must tie it, with no contribution from the other level.
        assert_eq!(settle(1, 4, old), [1, 1]);
    }
}

#[test]
fn earlier_repair_level_excludes_lower_gains() {
    let mut p = Productivity::new(vec![1, 1], 0, 1);
    p.observe(0, 8, 24);
    p.observe(1, 8, 24);
    p.credit(0, 4, Some(2));
    p.credit(1, 1, Some(0));
    p.credit(0, 4, Some(1));
    assert!(p.finish());
    assert_eq!(p.weights(), [1, 3]);
}
#[test]
fn precision_witness_drives_the_seeded_scheduler() {
    use super::{CandidateId, MoveStreamContext, UnionScheduler, UnionSelectionOrder};
    use crate::stats::choice::{Ledger, Trial};
    for side in 0..2 {
        for seed in 0..256 {
            let context = MoveStreamContext::new(0, seed, None);
            let scheduler = |weights| {
                UnionScheduler::new(2, UnionSelectionOrder::StratifiedRandom, context, weights)
            };
            let mut work = Ledger::new(vec![vec![0, 0]], 1);
            work.protect_effects = true;
            let initial = vec![1, 1];
            let original = initial.as_ptr();
            let mut active = scheduler(initial);
            active.activate(0, &mut work);
            let policy = work.policies[0].as_mut().unwrap();
            assert_eq!(policy.owned_base().as_ptr(), original);
            let mut equal = scheduler(vec![1, 1]);
            let first = equal.next_child(2, |_| Some(CandidateId::new(0))).unwrap();
            assert_eq!(policy.reserve(), Some(first.0), "seed {seed}");
            for (winner, gain) in [(side, 1), (side ^ 1, 4)] {
                for lane in 0..2 {
                    policy.observe(lane, 8, 24);
                }
                policy.reward(winner, gain);
                assert!(policy.finish());
            }
            let mut floor = vec![98304; 2];
            floor[side] = 32768;
            let mut floored = scheduler(floor);
            let mut exact = vec![91022; 2];
            exact[side] = 40050;
            assert_eq!(policy.weights(), [exact[0] / 2, exact[1] / 2]);
            let mut reference = scheduler(exact);
            let mut counts = [0; 2];
            work.start_step();
            for i in 0..16 {
                let (a, _) = active
                    .next_observed(2, 0, &mut work, |_, _| Some(CandidateId::new(i)))
                    .unwrap();
                work.consume(0, Trial::Reject);
                let id = CandidateId::new(i);
                let expected = reference.next_child(2, |_| Some(id)).unwrap();
                assert_eq!(a, expected.0, "seed {seed}, orientation {side}, turn {i}");
                let (b, _) = floored
                    .next_child(2, |_| Some(CandidateId::new(i)))
                    .unwrap();
                counts[0] += usize::from(a == side);
                counts[1] += usize::from(b == side);
            }
            assert_eq!(counts, [5, 4], "seed {seed}, orientation {side}");
        }
    }
}

#[test]
fn forced_turns_bound_debt_before_a_reward_reversal() {
    use crate::stats::choice::{TurnTrace, TURN_TRACE};
    // The disabled lane must neither age nor dilute the three live shares.
    for offset in 0..4 {
        let mut policy = Productivity::new(vec![3, 0, 1, 1], offset, 3);
        let mut age = [0u64; 4];
        let mut forced = 0;
        let mut recovered = [0; 4];
        for window in 0..128 {
            let winner = if window < 96 { 0 } else { 2 };
            for i in [0, 2, 3] {
                policy.observe(i, 8, if i == winner { 8 } else { 800 });
            }
            policy.reward(winner, 8);
            assert!(policy.finish());
            policy.restart();
            for _ in 0..24 {
                let next = policy.reserve().unwrap();
                assert_ne!(next, 1);
                let oldest = *age.iter().max().unwrap();
                if oldest >= 12 {
                    let expected = (0..4)
                        .map(|k| (offset + 3 * k) % 4)
                        .find(|&j| age[j] == oldest)
                        .unwrap();
                    assert_eq!(next, expected);
                    forced += 1;
                }
                policy.consume(next, true);
                if window >= 112 {
                    recovered[next] += 1;
                }
                for j in [0, 2, 3] {
                    age[j] = if next == j { 0 } else { age[j] + 1 };
                    assert!(age[j] < 15);
                }
                TURN_TRACE.set(Some(TurnTrace::default()));
                policy.restart();
                let trace = TURN_TRACE.take().unwrap();
                let turns = &trace.debts[0];
                assert_eq!(turns[1], (0, 0, 0));
                assert_eq!(turns.iter().map(|t| t.0).sum::<i128>(), 0);
                let cap = i128::from(policy.weights().iter().sum::<u64>()) << 32;
                for (i, &(debt, observed_age, _)) in turns.iter().enumerate() {
                    assert_eq!(observed_age, age[i]);
                    if oldest >= 12 {
                        assert!(debt.abs() <= cap);
                    }
                }
            }
        }
        assert!(forced > 0);
        assert!(
            recovered[2] > recovered[0] && recovered[0] > recovered[3],
            "{recovered:?}"
        );
    }
}

#[test]
fn sparse_turns_visit_only_enabled_lanes_in_original_seed_order() {
    let mut weights = vec![0; 65536];
    for i in [3, 900, 65534] {
        weights[i] = 1;
    }
    // Walk backwards starting on a disabled child. Keep original IDs even
    // when the declaration is wider than the enabled-child limit.
    let mut policy = Productivity::new(weights, 901, 65535);
    assert_eq!(policy.turn_order(), &[900, 3, 65534]);
    for _ in 0..8 {
        for lane in [900, 3, 65534] {
            assert_eq!(policy.reserve(), Some(lane));
            policy.consume(lane, true);
            policy.observe(lane, 1, 1);
        }
    }
    policy.reward(3, 4);
    assert!(policy.finish_observed(true));
    policy.restart();
    assert_eq!(policy.reserve(), Some(3));
    policy.exhausted(3);
    policy.consume(3, false);
    let (lane, event) = policy.redirect().unwrap();
    assert_eq!((lane, event.previous_lane), (3, 900));
    for lane in [900, 65534] {
        assert_eq!(policy.reserve(), Some(lane));
        policy.exhausted(lane);
        policy.consume(lane, false);
    }
    assert_eq!(policy.reserve(), None);
    policy.restart();
    assert_eq!(policy.reserve(), Some(3));
}
