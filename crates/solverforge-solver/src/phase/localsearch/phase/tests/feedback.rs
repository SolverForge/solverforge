use super::*;
use crate::stats::choice::Trial;
use solverforge_core::score::{BendableScore, HardSoftScore, SoftScore};

#[test]
fn repair_beats_soft_gain() {
    let before = HardSoftScore::of(-1, i64::MAX);
    let after = HardSoftScore::of(0, i64::MIN);
    let event = Progress::classify(before, before, after, Some(after));
    assert_eq!(event.level, Some((0, ScoreLevel::Hard, 1)));
    let mut counts = Counts::default();
    event.record(after, &mut None, &mut counts);
    assert_eq!(
        (counts.direct_gain, counts.soft_gain, counts.restorations),
        (4, 0, 1)
    );
}

#[test]
fn second_soft_is_not_hard() {
    let before = BendableScore::<1, 2>::of([0], [1, -2]);
    let after = BendableScore::<1, 2>::of([0], [1, -1]);
    assert_eq!(
        Progress::classify(before, before, after, Some(after)).level,
        Some((2, ScoreLevel::Soft, 1))
    );
}

#[test]
fn negative_extreme_does_not_overflow() {
    let before = SoftScore::of(i64::MIN);
    let after = SoftScore::of(i64::MAX);
    assert_eq!(
        Progress::classify(before, before, after, Some(after)).level,
        Some((0, ScoreLevel::Soft, i128::from(u64::MAX)))
    );
}

#[test]
fn working_credit_requires_a_fresh_maximum_per_choice() {
    let mut history = History::new(vec![vec![0, 0]], 2);
    for (id, (child, old, new)) in [
        (0, 2, 1),
        (0, 1, 2),
        (0, 2, 1),
        (0, 1, 2),
        (1, 2, 1),
        (1, 1, 2),
        (0, 2, 2),
    ]
    .into_iter()
    .enumerate()
    {
        history.ledger.start_step();
        history.ledger.attempt(0, child, true, false);
        history.ledger.consume(0, Trial::Retain(id));
        let best = SoftScore::of(5);
        history.committed(id, SoftScore::of(old), best, SoftScore::of(new), Some(best));
    }
    let row = &history.ledger.report.nodes[0];
    assert_eq!((row[0].direct_gain, row[1].direct_gain), (1, 1));
}

#[test]
fn speculative_suffix_never_trains() {
    let mut history = History::new(vec![vec![0, 0]], 2);
    let w = &mut history.ledger;
    w.start_step();
    w.attempt(0, 0, true, false);
    w.slot(1);
    w.attempt(0, 1, false, true);
    w.attempt(0, 1, true, false);
    w.slot(2);
    w.attempt(0, 0, false, false);
    w.consume(0, Trial::Retain(0));
    w.close_window(false);
    let best = SoftScore::of(0);
    let new = SoftScore::of(1);
    history.committed(0, best, best, new, Some(new));
    let row = &history.ledger.report.nodes[0];
    assert_eq!(
        (row[0].attempts, row[0].speculative, row[0].direct_gain),
        (1, 1, 4)
    );
    assert_eq!(
        row[1],
        Counts {
            speculative: 2,
            ..Counts::default()
        }
    );
}
#[test]
fn custom_priority_overrides_the_storage_order() {
    use crate::phase::hard_delta_tests::SplitHardScore;
    let before = SplitHardScore::new([0, 100, -3]);
    let after = SplitHardScore::new([0, -100, -2]);
    let event = Progress::classify(before, before, after, Some(after));
    assert!(event.incumbent);
    assert_eq!(event.level, None);
    let mut counts = Counts::default();
    event.record(after, &mut None, &mut counts);
    assert_eq!((counts.comparison_gain, counts.soft_gain), (4, 0));
}
