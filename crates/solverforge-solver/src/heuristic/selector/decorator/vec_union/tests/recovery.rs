use super::{Productivity, TURN};

#[test]
fn alternating_exhaustion_restores_only_enabled_lanes_with_exact_survivor_debt() {
    // Seeded order A, B, C = 4, 2, 0, starting on a disabled sibling.
    let mut policy = Productivity::new(vec![3, 0, 3, 0, 3, 0], 5, 5);
    // After A retires, paying B leaves B/C at -3/+3, scaled by 9/6 on
    // reopening. When C retires, A/B project to 2/-1, center to 1.5/-1.5
    // and swap signs on paying A. Debts below are in quarter units.
    for (empty, paid, next, debts, ages) in [
        (4, 2, 0, [18, 0, -18, 0, 0, 0], [2, 0, 0, 0, 0, 0]),
        (0, 4, 2, [0, 0, 9, 0, -9, 0], [0, 0, 2, 0, 0, 0]),
    ] {
        assert_eq!(policy.reserve(), Some(empty));
        policy.exhausted(empty);
        policy.consume(empty, false);
        assert_eq!(policy.reserve(), Some(paid));
        policy.consume(paid, true);
        // A speculative retirement must not erase the next survivor's credit.
        assert_eq!(policy.reserve(), Some(next));
        policy.exhausted(next);
        policy.restart();
        assert_eq!(policy.committed.total, 9);
        for (i, turn) in policy.committed.turns.iter().enumerate() {
            assert_eq!(turn.live, i % 2 == 0);
            assert_eq!(turn.debt, i128::from(debts[i]) * (TURN / 4));
            assert_eq!(turn.age, ages[i]);
        }
    }
    assert_eq!(policy.reserve(), Some(2));
}

#[test]
fn a_late_sparse_winner_takes_the_lead_while_the_schedule_chooses_its_own_samples() {
    for lanes in 3..=6 {
        let late = lanes - 1;
        for offset in 0..lanes {
            let mut policy = Productivity::new(vec![1; lanes], offset, 1);
            let mut pulls = 0;
            for window in 0..96 {
                let mut settled = false;
                // Every pull is its own step. Overdue turns must give each
                // lane a sample before the minimum window length is reached.
                for turn in 1..=8 * lanes {
                    let lane = policy.reserve().unwrap();
                    policy.consume(lane, true);
                    let costly = lane == 0 && window >= 24;
                    policy.observe(lane, 1, if costly { 80 } else { 8 });
                    if window < 48 {
                        if lane != late {
                            policy.reward(lane, 4);
                        }
                    } else if lane == late {
                        // From here only one in 16 of its own pulls wins.
                        pulls += 1;
                        if pulls % 16 == 0 {
                            policy.reward(lane, 4);
                        }
                    }
                    settled = policy.finish();
                    assert_eq!(settled, turn == 8 * lanes, "{lanes} {offset} {window}");
                    policy.restart();
                }
                assert!(settled);
                let weights = policy.weights();
                let (last, others) = weights.split_last().unwrap();
                if window == 23 {
                    assert!(others.iter().all(|w| w > last), "{weights:?}");
                }
                if window == 47 {
                    // Lane zero still wins on every pull, only its cost rose.
                    assert!(others[1..].iter().all(|&w| w > others[0]), "{weights:?}");
                }
                // Six windows clear the old winners' history. Dry windows
                // between later sparse wins must not undo the recovery.
                if window >= 53 {
                    assert!(others.iter().all(|w| last > w), "{window}: {weights:?}");
                }
            }
            assert_eq!((policy.shifts, policy.failures), (0, 0));
        }
    }
}
