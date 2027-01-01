use super::super::productivity::Productivity;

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
