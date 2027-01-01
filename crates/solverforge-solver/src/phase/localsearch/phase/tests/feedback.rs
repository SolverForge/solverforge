#[path = "feedback/compiled.rs"]
mod compiled;

use super::*;
use crate::stats::choice::Trial;
use solverforge_core::score::{BendableScore, HardSoftScore, SoftScore};

#[path = "feedback/escape.rs"]
mod escape;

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
fn repeated_restoration_counts_each_commit_but_only_credits_fresh_scores() {
    let mut history = History::new(vec![vec![0, 0]], 1);
    history.ledger.protect_effects = true;
    let broken = HardSoftScore::of(-1, 0);
    let best = HardSoftScore::of(0, 10);
    for (id, (lane, soft)) in [(0, 2), (0, 2), (0, 1), (1, 2), (0, 3)]
        .into_iter()
        .enumerate()
    {
        history.begin_step(broken);
        history.ledger.attempt(0, lane, true, false);
        history.ledger.consume(0, Trial::Retain(id));
        let repaired = HardSoftScore::of(0, soft);
        history.fingerprint(7);
        history.committed(id, broken, best, repaired, Some(best));
        history.finish_step();
        history.begin_step(repaired);
        history.ledger.attempt(0, 1, true, false);
        history.ledger.consume(0, Trial::Retain(id));
        history.fingerprint(7);
        history.committed(id, repaired, best, broken, Some(best));
        history.finish_step();
    }
    let row = &history.ledger.report.nodes[0];
    assert!(row.iter().all(|c| c.repeated_fingerprints == 0));
    assert_eq!((row[0].restorations, row[1].restorations), (4, 1));
    assert_eq!((row[0].repair_commits, row[1].repair_commits), (4, 1));
    assert_eq!((row[0].credited_commits, row[1].credited_commits), (2, 1));
    assert_eq!((row[0].direct_gain, row[1].direct_gain), (8, 4));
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
    assert_eq!(history.maxima.capacity(), 0);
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
#[test]
fn medium_and_decimal_gains_keep_their_indexed_priority() {
    use solverforge_core::score::{HardMediumSoftScore, HardSoftDecimalScore};

    let before = HardMediumSoftScore::of(-1, -3, 100);
    let next = HardMediumSoftScore::of(-1, -2, -100);
    assert_eq!(
        Progress::classify(before, before, next, Some(next)).level,
        Some((1, ScoreLevel::Medium, 1))
    );
    let before = HardSoftDecimalScore::of_scaled(-1, -7);
    let next = HardSoftDecimalScore::of_scaled(-1, -4);
    assert_eq!(
        Progress::classify(before, before, next, Some(next)).level,
        Some((1, ScoreLevel::Soft, 3))
    );
}

#[test]
fn custom_repair_credit_does_not_depend_on_the_soft_delta_sign() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    use crate::phase::hard_delta_tests::SplitHardScore;

    for positive in 0..2 {
        let mut h = History::new(vec![vec![0, 0]], 1);
        h.ledger.protect_effects = true;
        let mut score = SplitHardScore::new([0, 0, -17]);
        for id in 0..16 {
            h.begin_step(score);
            let policy =
                h.ledger.policies[0].get_or_insert_with(|| Productivity::new(vec![1, 1], 0, 1));
            let lane = policy.reserve().unwrap();
            h.ledger.attempt(0, lane, true, false);
            h.ledger.consume(0, Trial::Retain(id));
            // The final hard level decides every comparison. The earlier soft
            // coordinate rises for one lane and falls for the other.
            let delta = if lane == positive { 1 } else { -1 };
            let next = SplitHardScore::new([0, score.level_number(1) + delta, id as i64 - 16]);
            h.committed(id, score, score, next, Some(next));
            score = next;
            h.finish_step();
        }
        assert_eq!(h.ledger.report.updates, vec![(0, vec![1, 1])]);
        for counts in &h.ledger.report.nodes[0] {
            assert_eq!(
                (counts.committed, counts.comparison_gain, counts.soft_gain),
                (8, 32, 0)
            );
        }
    }
}

#[test]
fn repair_history_does_not_dominate_feasible_search() {
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    let broken = HardSoftScore::of(-1, 0);
    let feasible = HardSoftScore::of(0, 0);
    h.begin_step(broken);
    *maximum(&mut h.maxima, 0, 0) = Some(broken);
    h.begin_step(feasible);
    assert!(h.maxima.is_empty());
    h.begin_step(broken);
    assert_eq!(h.maxima[0][0], Some(broken));
}

#[test]
fn plateau_is_not_exhaustion() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    let score = SoftScore::of(0);
    h.begin_step(score);
    h.ledger.policies[0] = Some(Productivity::new(vec![1, 1], 0, 1));
    for expected in [SearchBias::Ordinary, SearchBias::Broaden] {
        assert_eq!(h.bias(), expected);
        assert_eq!(h.context, Context::Progress);
        let p = h.ledger.policies[0].as_mut().unwrap();
        p.observe(0, 8, 24);
        p.observe(1, 8, 24);
        h.finish_step();
        h.begin_step(score);
    }
    assert_eq!(h.context, Context::Plateau);
    assert_eq!(h.bias(), SearchBias::Escape);
    assert!(h.ledger.policies[0].is_none());
    h.ledger.attempt(0, 1, true, false);
    h.ledger.consume(0, Trial::Retain(7));
    let best = SoftScore::of(1);
    h.region(Some((0, 1)));
    h.committed(7, score, score, best, Some(best));
    h.finish_step();
    h.begin_step(best);
    assert_eq!(h.context, Context::Progress);
    assert!(h.ledger.policies[0].is_some());
    assert_eq!(h.bias(), SearchBias::Focus(0, 1));
    let lane = h.ledger.policies[0].as_mut().unwrap().reserve().unwrap();
    h.ledger.attempt(0, lane, true, false);
    h.ledger.consume(0, Trial::Retain(8));
    h.region(Some((0, 1)));
    h.committed(8, best, best, best, None);
    h.finish_step();
    h.begin_step(best);
    assert_eq!(h.bias(), SearchBias::Broaden);
}
#[test]
fn cancel_at_window_capacity_drops_failed_tail_and_retained_winner() {
    use crate::phase::localsearch::parallel::MAX_PARALLEL_EVALUATION_WINDOW as WIDTH;
    for consumed in 1..=WIDTH {
        let mut history = History::new(vec![vec![0, 0]], WIDTH);
        let w = &mut history.ledger;
        w.start_step();
        for i in 0..WIDTH {
            w.slot(i);
            w.attempt(0, 0, true, false);
            w.trial(i, 2, true);
        }
        w.slot(WIDTH);
        w.attempt(0, 1, false, false);
        for i in 0..consumed {
            w.consume(i, Trial::Retain(i));
        }
        w.close_window(false);
        let row = &w.report.nodes[0];
        assert_eq!(row[0].attempts, consumed as u64);
        assert_eq!(row[0].speculative, (WIDTH - consumed) as u64);
        assert_eq!(row[0].work.scores, consumed as u128);
        assert_eq!(row[0].speculative_work.scores, (WIDTH - consumed) as u128);
        assert_eq!((row[1].attempts, row[1].speculative), (0, 1));
        w.start_step();
        w.attempt(0, 1, true, false);
        w.consume(0, Trial::Retain(0));
        let old = SoftScore::of(0);
        let new = SoftScore::of(1);
        history.committed(0, old, old, new, Some(new));
        let row = &history.ledger.report.nodes[0];
        assert_eq!((row[0].committed, row[0].direct_gain), (0, 0));
        assert_eq!((row[1].committed, row[1].direct_gain), (1, 4));
    }
}
#[test]
fn collision_does_not_prune() {
    let mut history = History::new(vec![vec![0, 0]], 1);
    history.ledger.protect_effects = true;
    let score = SoftScore::of(0);
    for (i, key) in [7, 11, 7].into_iter().enumerate() {
        history.begin_step(score);
        history.ledger.attempt(0, i % 2, true, false);
        history.ledger.consume(0, Trial::Retain(i));
        history.region(Some((0, i)));
        history.fingerprint(key);
        history.committed(i, score, score, score, None);
        assert_eq!(
            history.bias(),
            if i == 2 {
                SearchBias::Broaden
            } else {
                SearchBias::Ordinary
            }
        );
        assert_eq!(history.ledger.report.commits, (i + 1) as u64);
    }
    let row = &history.ledger.report.nodes[0];
    assert_eq!(row[0].repeated_fingerprints, 1);
    assert_eq!(row[1].repeated_fingerprints, 0);
    let mut recent = Recent::default();
    assert!(!recent.insert(0));
    for id in 1..=recent.keys.len() {
        assert!(!recent.insert(id as u64));
    }
    assert!(!recent.insert(0));
    assert!(recent.insert(0));
}
#[test]
fn only_the_improving_lane_receives_credit() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    let score = SoftScore::of(0);
    h.begin_step(score);
    h.ledger.policies[0] = Some(Productivity::new(vec![1, 1], 0, 1));
    for i in 0..2 {
        h.begin_step(score);
        let lane = h.ledger.policies[0].as_mut().unwrap().reserve().unwrap();
        assert_eq!(lane, i);
        h.ledger.attempt(0, lane, true, false);
        h.ledger.consume(0, Trial::Retain(i));
        let new = SoftScore::of(i as i64);
        h.region(Some((0, i)));
        h.fingerprint(7);
        h.committed(i, score, score, new, Some(new));
        h.finish_step();
    }
    let row = &h.ledger.report.nodes[0];
    assert_eq!(row[1].repeated_fingerprints, 1);
    assert_eq!((row[0].direct_gain, row[1].direct_gain), (0, 4));
    assert_eq!(h.bias(), SearchBias::Focus(0, 1));
    let policy = h.ledger.policies[0].as_ref().unwrap();
    assert_eq!([policy.pending_reward(0), policy.pending_reward(1)], [0, 4]);
}
#[test]
fn a_plateau_win_reaches_the_next_acceptor_sample_without_resetting_later_drought() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    let mut h = History::new(vec![vec![0, 0]], 1);
    h.ledger.protect_effects = true;
    let mut score = SoftScore::of(0);
    let mut windows = Vec::new();
    // Two dry windows, one escape win, two dry windows, then the remaining
    // fifteen turns of the original escape window.
    for id in 0..80 {
        h.begin_step(score);
        let policy =
            h.ledger.policies[0].get_or_insert_with(|| Productivity::new(vec![1, 1], 0, 1));
        let lane = policy.reserve().unwrap();
        h.ledger.attempt(0, lane, true, false);
        h.ledger.consume(0, Trial::Retain(id));
        let selected = if id == 32 { SoftScore::of(1) } else { score };
        h.committed(id, score, score, selected, Some(selected));
        score = selected;
        if let Some(progress) = h.finish_step() {
            windows.push((h.context, progress));
        }
    }
    // Acceptor samples span consecutive callbacks, not suspended contexts.
    // Only the third sample contains the improvement at decision 32.
    let mut expected = vec![(Context::Progress, false); 4];
    expected[2].1 = true;
    expected.push((Context::Plateau, false));
    assert_eq!(windows, expected);
    // The escape window earned its credit before both recent dry windows.
    // Closing it is not another improvement. Stay in escape until a new win.
    h.begin_step(score);
    assert_eq!(h.context, Context::Plateau);
    assert_eq!(h.bias(), SearchBias::Escape);
    let lane = h.ledger.policies[0].as_mut().unwrap().reserve().unwrap();
    h.ledger.attempt(0, lane, true, false);
    h.ledger.consume(0, Trial::Retain(80));
    let best = SoftScore::of(2);
    h.committed(80, score, score, best, Some(best));
    h.finish_step();
    h.begin_step(best);
    assert_eq!(h.context, Context::Progress);
}

#[test]
fn a_disfavoured_lane_recovers_after_two_dry_windows() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    for first in 0..2 {
        let mut h = History::new(vec![vec![0, 0]], 1);
        h.ledger.protect_effects = true;
        let mut score = SoftScore::of(0);
        let mut windows = 0;
        let mut counts = [[0usize; 2]; 8];
        let mut expected = None;
        let mut gap = [0; 2];
        // Eight full progress windows plus the single plateau commit.
        for id in 0..129 {
            h.begin_step(score);
            let p =
                h.ledger.policies[0].get_or_insert_with(|| Productivity::new(vec![1, 1], first, 1));
            let lane = p.reserve().unwrap();
            if let Some(next) = expected.take() {
                assert_eq!(h.context, Context::Progress);
                assert_eq!(lane, next, "return must resume the saved turn");
                assert_eq!(h.bias(), SearchBias::Focus(0, 1));
            }
            if windows == 3 && counts[3] == [0, 0] {
                assert_eq!(h.context, Context::Plateau);
                assert_eq!(h.bias(), SearchBias::Escape);
                // The progress cursor is inactive. Inspect its next reservation;
                // begin_step restores tentative state from committed debt.
                let saved = h.inactive[Context::Progress as usize]
                    .as_mut()
                    .unwrap()
                    .policies[0]
                    .as_mut()
                    .unwrap();
                assert!(saved.weights()[0] > saved.weights()[1]);
                expected = saved.reserve();
            }
            counts[windows][lane] += 1;
            gap[lane] = 0;
            gap[1 - lane] += 1;
            assert!(gap[1 - lane] < 16);
            h.ledger.attempt(0, lane, true, false);
            h.ledger.consume(0, Trial::Retain(id));
            let gain = (windows == 0 && lane == 0)
                || (windows >= 3 && lane == 1)
                || h.context == Context::Plateau;
            let selected = if gain {
                SoftScore::of(id as i64 + 1)
            } else {
                score
            };
            h.region(Some((0, 1)));
            h.committed(id, score, score, selected, Some(selected));
            score = selected;
            if h.finish_step().is_some() {
                windows += 1;
            }
        }
        assert_eq!(windows, 8);
        assert!(counts[1][0] > counts[1][1]);
        assert!(counts[7][1] > counts[7][0]);
        assert_eq!(h.ledger.report.context_changes, 2);
    }
}

#[test]
fn overflow_discards_only_the_damaged_window_without_advancing_drought() {
    use crate::heuristic::selector::decorator::vec_union::productivity::Productivity;
    use crate::stats::choice::Cost;
    for attempts in [1, 16] {
        let mut h = History::new(vec![vec![0, 0], vec![0, 0]], 1);
        h.ledger.protect_effects = true;
        let score = SoftScore::of(1);
        h.begin_step(score);
        for p in &mut h.ledger.policies {
            *p = Some(Productivity::new(vec![1, 1], 0, 1));
        }
        *maximum(&mut h.maxima, 0, 0) = Some(score);
        *maximum(&mut h.maxima, 1, 0) = Some(score);
        for turn in 0..attempts {
            let lane = h.ledger.policies[0].as_mut().unwrap().reserve().unwrap();
            h.ledger.attempt(0, lane, true, false);
            if turn == 0 {
                h.ledger.meter.probes = u128::MAX;
                h.ledger.charge(0, lane, Cost::default());
            }
            h.ledger.consume(0, Trial::Reject);
        }
        assert_eq!(h.finish_step(), None);
        assert_eq!(h.drought, 0);
        assert_eq!(h.maxima[0], [None]);
        assert_eq!(h.maxima[1], [Some(score)]);
        assert_eq!(h.ledger.policies[1].as_ref().unwrap().failures, 0);
        h.begin_step(score);
        let p = h.ledger.policies[0].as_mut().unwrap();
        assert_eq!(p.failures, 1);
        assert_eq!(p.weights(), [1, 1]);
        p.observe(0, 8, 24);
        p.observe(1, 8, 24);
        p.reward(1, 4);
        assert_eq!(h.finish_step(), Some(false));
        assert_eq!(h.drought, 1);
        assert_eq!(h.ledger.policies[0].as_ref().unwrap().weights(), [1, 3]);
    }
}
