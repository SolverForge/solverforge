// Acceptance, slot replacement, and exact ring minimum/count invariants.

use super::*;
use solverforge_core::score::SoftScore;

#[derive(Clone)]
struct TestSolution;

impl PlanningSolution for TestSolution {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        None
    }

    fn set_score(&mut self, _: Option<Self::Score>) {}
}

fn dlas(size: usize) -> DiversifiedLateAcceptanceAcceptor<TestSolution> {
    let mut acceptor = DiversifiedLateAcceptanceAcceptor::new(size);
    acceptor.phase_started(&SoftScore::of(-100));
    acceptor
}

#[test]
fn only_committed_dominating_gains_reanchor_adaptive_history() {
    use solverforge_core::score::HardSoftScore;

    #[derive(Clone)]
    struct Plan;
    impl PlanningSolution for Plan {
        type Score = HardSoftScore;
        fn score(&self) -> Option<Self::Score> {
            None
        }
        fn set_score(&mut self, _: Option<Self::Score>) {}
    }

    for adaptive in [false, true] {
        let mut a = DiversifiedLateAcceptanceAcceptor::<Plan>::new(8);
        if adaptive {
            a.enable_adaptive_history();
        }
        let start = HardSoftScore::of(-2, 0);
        let soft = HardSoftScore::of(-2, 1);
        let feasible = HardSoftScore::of(0, -100);
        a.phase_started(&start);
        let storage = a.previous_scores.as_ptr();
        for _ in 0..11 {
            assert!(a.is_accepted(&start, &start, None));
        }
        a.search_window(false);
        let len = if adaptive { 6 } else { 8 };
        assert_eq!(a.previous_scores.len(), len);
        assert!(a.is_accepted(&start, &soft, None));
        a.step_ended(&soft, None);
        // Without a reset, this rejection-heavy sample would widen the next window.
        for _ in 0..len {
            assert!(!a.is_accepted(&soft, &start, None));
        }
        assert!(a.is_accepted(&soft, &feasible, None));
        assert_eq!(a.late_worse_score, start);
        assert_eq!(a.late_worse_occurrences, len - 2);
        let cursor = a.late_score_index;
        a.step_ended(&feasible, None);
        a.search_window(false);
        assert_eq!(a.previous_scores.len(), len);
        assert_eq!(a.late_score_index, cursor);
        assert_eq!(a.previous_scores.as_ptr(), storage);
        if adaptive {
            assert_eq!(a.late_worse_occurrences, len);
            assert_eq!(a.previous_scores, vec![feasible; len]);
        }
        assert_eq!(
            a.is_accepted(&feasible, &HardSoftScore::of(-1, 100), None),
            !adaptive
        );
        if adaptive {
            a.phase_started(&start);
            a.search_window(false);
            assert_eq!(a.previous_scores.as_ptr(), storage);
            assert_eq!(a.previous_scores, vec![start; 8]);
            assert_eq!(a.late_score_index, 0);
            assert_eq!(a.late_worse_score, start);
            assert_eq!(a.late_worse_occurrences, 8);
        }
    }
}

#[test]
fn repeated_minimum_scores_count_every_occurrence() {
    let mut acceptor = dlas(2);
    for _ in 0..2 {
        assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-110), None));
    }
    assert_eq!(acceptor.late_worse_occurrences, 2);
    assert_eq!(acceptor.late_worse_score, SoftScore::of(-110));
}

#[test]
fn replacing_non_minimum_with_non_minimum_keeps_occurrence_count() {
    let mut acceptor = dlas(3);
    acceptor.previous_scores = vec![
        SoftScore::of(-120),
        SoftScore::of(-100),
        SoftScore::of(-100),
    ];
    acceptor.late_worse_score = SoftScore::of(-120);
    acceptor.late_worse_occurrences = 1;
    acceptor.late_score_index = 1;
    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-90), None));
    assert_eq!(acceptor.late_worse_occurrences, 1);
}

#[test]
fn cached_minimum_and_count_match_ring_after_each_candidate() {
    for size in 1..=8 {
        let mut acceptor = dlas(size);
        let mut draw = 0x5a17_u64;
        for _ in 0..2_000 {
            draw = draw.wrapping_mul(6364136223846793005).wrapping_add(1);
            let current = SoftScore::of(-100 - ((draw >> 32) % 80) as i64);
            draw = draw.wrapping_mul(6364136223846793005).wrapping_add(1);
            let candidate = SoftScore::of(-100 - ((draw >> 32) % 80) as i64);
            let minimum = *acceptor.previous_scores.iter().min().unwrap();
            let expected_acceptance = candidate == current || candidate > minimum;
            assert_eq!(
                acceptor.is_accepted(&current, &candidate, None),
                expected_acceptance
            );
            let minimum = *acceptor.previous_scores.iter().min().unwrap();
            let count = acceptor
                .previous_scores
                .iter()
                .filter(|score| **score == minimum)
                .count();
            assert_eq!(acceptor.late_worse_score, minimum);
            assert_eq!(acceptor.late_worse_occurrences, count);
        }
    }
}

#[test]
fn accepts_improvement_over_current() {
    let mut acceptor = dlas(5);
    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-90), None));
}

#[test]
fn accepts_equality_with_current() {
    // Paper arm one: accept == current. -100 == -100.
    let mut acceptor = dlas(3);
    assert!(acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-100), None));
}

#[test]
fn rejects_worse_than_late_worse() {
    // size 5, all slots = -100 → lateWorse = -100. Move -110 is worse than the
    // current step AND not > lateWorse: reject.
    let mut acceptor = dlas(5);
    assert!(!acceptor.is_accepted(&SoftScore::of(-90), &SoftScore::of(-110), None));
}

#[test]
fn accepts_better_than_late_worse_after_worsening() {
    // Drive the ring worse: accepted equal-to-current moves at -100 for size 3
    // slots each store -100 (current = -100, slot = -100: current == late, so
    // neither worsening (-100 < -100 is false) nor better arms fire — slots stay
    // -100). Then a worsening accepted move -110 at the front slot: accept arm
    // fails (move == -110 > lateWorse -100? no; move == current -110? yes →
    // accepted), current = -110 < slot -100 → update to -110 at index 0.
    // lateWorse = -110, occurrences = 1.
    let mut acceptor = dlas(3);
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-110), None));
    // Slot 0 now -110, ring index 1. lateWorse = -110.
    // A move -105 vs current -110: improves current → accept via > lateWorse.
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-105), None));
    // Slot 1 was -100, current(-105) > late(-100)? No. current > step(-110)?
    // Yes but both arms required for better; worsening? -105 < -100? No →
    // no slot update. lateWorse stays -110. Index → 2.
}

#[test]
fn diversification_slot_update_on_worsening() {
    // size 1: every accepted worsening move replaces the single slot.
    let mut acceptor = dlas(1);
    assert!(acceptor.is_accepted(&SoftScore::of(-95), &SoftScore::of(-95), None));
    // current -95 == slot -100? -95 > -100 → better arm needs > step too, step -95:
    // current(-95) > late(-100) && > previous(-95)=false → no update.
    // lateWorse stays -100 (slot untouched).
    let mut acceptor = dlas(1);
    assert!(acceptor.is_accepted(&SoftScore::of(-120), &SoftScore::of(-120), None));
    // Accepted (== current). current -120 < slot -100 → update → slot/lateWorse -120.
    // Next: move -115 (> lateWorse -120) accepted.
    assert!(acceptor.is_accepted(&SoftScore::of(-120), &SoftScore::of(-115), None));
}

#[test]
fn ring_advances_per_candidate_even_on_reject() {
    // size 2. Call with a rejected candidate: index still advances.
    let mut acceptor = dlas(2);
    // Call 1: reject (move -110, current -90, lateWorse -100). Index 0 → 1.
    assert!(!acceptor.is_accepted(&SoftScore::of(-90), &SoftScore::of(-110), None));
    // Call 2: slot at index 1 = -100. Make index-1 slot -110 via accepted equal:
    // move == current == -110 → accepted; current -110 < slot -100 → update slot 1
    // to -110. Index 1 → 0.
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-110), None));
    // Call 3 (index 0, slot -100): accepted worsening -120: current -120 < slot
    // -100 → update slot 0 → -120. lateWorse now min(-100?,-120...) = -120 with
    // occurrences 1. Index 0 → 1.
    assert!(acceptor.is_accepted(&SoftScore::of(-120), &SoftScore::of(-120), None));
    // Call 4 (index 1, slot -110): accepted equal -110: current -110 == slot -110 →
    // neither arm → no update.
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-110), None));
    // Call 5 (index 0, slot -120): move -130 rejected (== current? no, current
    // -110; > lateWorse -120? no).
    assert!(!acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-130), None));
}

#[test]
fn late_worse_recount_when_occurrences_exhaust() {
    let mut acceptor = dlas(2);
    for _ in 0..2 {
        assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-110), None));
    }
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-100), None));
    assert_eq!(acceptor.late_worse_score, SoftScore::of(-110));
    assert_eq!(acceptor.late_worse_occurrences, 1);
    assert!(acceptor.is_accepted(&SoftScore::of(-110), &SoftScore::of(-100), None));
    assert_eq!(acceptor.late_worse_score, SoftScore::of(-100));
    assert_eq!(acceptor.late_worse_occurrences, 2);
    assert!(!acceptor.is_accepted(&SoftScore::of(-100), &SoftScore::of(-105), None));
}

#[test]
fn worst_count_survives_shrink() {
    use std::collections::VecDeque;

    let mut a = dlas(8);
    a.enable_adaptive_history();
    a.phase_started(&SoftScore::of(-100));
    let mut history = VecDeque::from([-100; 8]);
    // Several trials share one incumbent. Only the winner becomes the next incumbent.
    for proposed in [-90, -90, -90, -95, -95, -92, -92, -91] {
        assert!(observe(&mut a, &mut history, -100, proposed));
    }
    a.step_ended(&SoftScore::of(-90), None);
    a.search_window(true);
    check_history(&a, &history);

    // Wrap onto both copies of the minimum, then evict them together.
    for _ in 0..3 {
        assert!(observe(&mut a, &mut history, -90, -90));
    }
    assert_eq!(history, [-95, -95, -92, -92, -91, -90, -90, -90]);
    a.search_window(false);
    history.drain(..2);
    check_history(&a, &history);

    // Reject at the new minimum. Growth duplicates the oldest surviving
    // minimum, not the discarded pair.
    assert!(!observe(&mut a, &mut history, -90, -92));
    a.search_window(false);
    history.push_front(-92);
    history.push_front(-92);
    assert_eq!(history, [-92, -92, -92, -91, -90, -90, -90, -92]);
    check_history(&a, &history);

    for _ in 0..3 {
        assert!(observe(&mut a, &mut history, -90, -89));
    }
    assert!(observe(&mut a, &mut history, -90, -91));
    // Rejections lower the high slots to the incumbent. Replacing the
    // last minimum must then discover all four copies of the next one.
    for _ in 0..3 {
        assert!(!observe(&mut a, &mut history, -91, -93));
    }
    assert!(observe(&mut a, &mut history, -91, -89));
    assert_eq!(history, [-89, -89, -89, -91, -91, -91, -91, -89]);
    assert!(!observe(&mut a, &mut history, -89, -91));
}

fn observe(
    a: &mut DiversifiedLateAcceptanceAcceptor<TestSolution>,
    history: &mut std::collections::VecDeque<i64>,
    current: i64,
    proposed: i64,
) -> bool {
    let worst = *history.iter().min().unwrap();
    let take = proposed == current || proposed > worst;
    assert_eq!(
        a.is_accepted(&SoftScore::of(current), &SoftScore::of(proposed), None),
        take
    );
    let old = history.pop_front().unwrap();
    let result = if take { proposed } else { current };
    history.push_back(if result > current {
        result
    } else {
        old.min(result)
    });
    check_history(a, history);
    take
}

#[test]
fn adaptive_candidate_history_matches_chronological_replay() {
    use std::collections::VecDeque;

    for nominal in 1usize..=17 {
        let mut a = dlas(nominal);
        a.enable_adaptive_history();
        a.phase_started(&SoftScore::of(-100));
        let storage = a.previous_scores.as_ptr();
        let mut history = VecDeque::from(vec![-100_i64; nominal]);
        let mut current = -100;
        let step = nominal.div_ceil(4);
        for window in 0..48 {
            let mut accepted = 0;
            let mut neutral = 0;
            for offset in [1, 3, 1, 2, 0, 3, 4, 4] {
                let proposed = match window % 6 {
                    0 | 1 => current,
                    2 | 3 => -1000,
                    _ => -100 + window / 6 + offset,
                };
                let take = observe(&mut a, &mut history, current, proposed);
                accepted += usize::from(take);
                neutral += usize::from(proposed == current);
                if take {
                    current = proposed;
                }
            }
            let progress = window % 6 == 5;
            let len = history.len();
            let target = match (progress, len.cmp(&nominal)) {
                (true, std::cmp::Ordering::Less) => nominal.min(len + step),
                (true, _) => nominal.max(len.saturating_sub(step)),
                _ if accepted <= 2 => (nominal * 2).min(len + step),
                _ if neutral >= 6 => nominal.div_ceil(2).max(len.saturating_sub(step)),
                _ => len,
            };
            while history.len() > target {
                history.pop_front();
            }
            while history.len() < target {
                history.push_front(history[0]);
            }
            a.search_window(progress);
            assert_eq!(storage, a.previous_scores.as_ptr());
            check_history(&a, &history);
        }
    }
}

fn check_history(
    a: &DiversifiedLateAcceptanceAcceptor<TestSolution>,
    history: &std::collections::VecDeque<i64>,
) {
    assert!(a.late_score_index < history.len());
    let (past, future) = a.previous_scores.split_at(a.late_score_index);
    assert!(future
        .iter()
        .chain(past)
        .copied()
        .eq(history.iter().copied().map(SoftScore::of)));
    let worst = *history.iter().min().unwrap();
    assert_eq!(a.late_worse_score, SoftScore::of(worst));
    assert_eq!(
        a.late_worse_occurrences,
        history.iter().filter(|&&s| s == worst).count()
    );
}

#[test]
fn fixed_history_restarts_in_place() {
    let mut acceptor = dlas(8);
    let ring = acceptor.previous_scores.as_ptr();
    let start = SoftScore::of(-7);
    acceptor.phase_started(&start);
    assert_eq!(acceptor.previous_scores.as_ptr(), ring);
    assert_eq!(acceptor.previous_scores, [start; 8]);
}
