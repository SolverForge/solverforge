use super::{Base, Productivity};

#[test]
fn restart_advances_from_committed_turns_without_copying_discarded_state() {
    let mut policy = Productivity::equal(2, 0);
    assert!(matches!(policy.schedule.base, Base::Equal(2)));
    for _ in 0..8 {
        for lane in [0, 1] {
            assert_eq!(policy.reserve(), Some(lane));
            policy.consume(lane, true);
            policy.observe(lane, 1, 1);
        }
    }
    assert!(policy.finish_observed(true));
    assert_eq!(
        policy.comparison.as_ref().unwrap().frozen.turns.capacity(),
        0
    );
    assert_eq!(policy.reserve(), Some(0));
    let speculative = policy.tentative.turns[0].debt;
    assert_ne!(speculative, policy.committed.turns[0].debt);
    policy.restart();
    assert_eq!(policy.tentative.turns[0].debt, speculative);
    assert_eq!(policy.reserve(), Some(0));
    policy.consume(0, true);
    policy.restart();
    assert_eq!(policy.reserve(), Some(1));
    policy.consume(1, true);
}
