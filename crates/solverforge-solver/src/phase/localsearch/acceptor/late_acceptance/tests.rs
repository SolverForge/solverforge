use super::*;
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

#[test]
fn adaptive_history_preserves_clocks_and_reanchors_only_on_hard_gain() {
    for adaptive in [false, true] {
        let mut a = LateAcceptanceAcceptor::<Plan>::new(8);
        if adaptive {
            a.enable_adaptive_history();
        }
        let start = HardSoftScore::of(-1, 0);
        a.phase_started(&start);
        let mut current = start;
        for i in 1..=11 {
            let next = HardSoftScore::of(-1, i);
            assert!(a.is_accepted(&current, &next, None));
            a.step_ended(&next, None);
            current = next;
        }
        a.search_window(true);
        for _ in 0..19 {
            assert!(!a.is_accepted(&current, &start, None));
        }
        assert_eq!(a.current_index, 11 % a.score_history.len());
        a.search_window(false);
        let threshold = if adaptive { 2 } else { 4 };
        assert!(!a.is_accepted(&current, &HardSoftScore::of(-1, threshold - 1), None));
        assert!(a.is_accepted(&current, &HardSoftScore::of(-1, threshold), None));
        assert!(a.is_accepted(&current, &HardSoftScore::of(-1, 4), None));
        a.search_window(true);
        assert!(!a.is_accepted(&current, &HardSoftScore::of(-1, 3), None));
        let better = HardSoftScore::of(0, -100);
        a.step_ended(&better, None);
        assert!(a.score_history.iter().all(|s| *s == Some(better)));
    }
}

#[test]
fn changing_lag_reads_actual_steps_across_wraps_and_restarts() {
    for nominal in 1usize..=17 {
        let mut a = LateAcceptanceAcceptor::<Plan>::new(nominal);
        a.enable_adaptive_history();
        let initial = HardSoftScore::of(-1, 0);
        a.phase_started(&initial);
        let allocation = a.score_history.as_ptr();
        let mut history = vec![initial; 2 * nominal];
        let mut lag = nominal;
        let delta = nominal.div_ceil(4);
        for i in 1..=512 {
            let current = *history.last().unwrap();
            let threshold = history[history.len() - lag];
            let below = HardSoftScore::of(-1, threshold.soft() - 1);
            assert!(!a.is_accepted(&current, &below, None));
            assert!(a.is_accepted(&current, &threshold, None));
            let mode = (i / 9) % 3;
            for _ in 0..8 {
                let trial = if mode == 0 { below } else { current };
                assert_eq!(a.is_accepted(&current, &trial, None), mode != 0);
            }
            a.search_window(mode == 2);
            lag = match mode {
                0 => (lag + delta).min(2 * nominal),
                1 => lag.saturating_sub(delta).max(nominal.div_ceil(2)),
                _ if lag > nominal => lag.saturating_sub(delta).max(nominal),
                _ => (lag + delta).min(nominal),
            };
            let next = HardSoftScore::of(-1, i);
            history.push(next);
            a.step_ended(&next, None);
            assert_eq!(a.lag, lag);
            assert_eq!(allocation, a.score_history.as_ptr());
        }
        a.step_ended(&HardSoftScore::of(0, -100), None);
        assert_eq!(a.lag, nominal);
        a.phase_started(&initial);
        assert!(a.score_history.iter().all(|s| *s == Some(initial)));
        assert_eq!(allocation, a.score_history.as_ptr());
    }
}
