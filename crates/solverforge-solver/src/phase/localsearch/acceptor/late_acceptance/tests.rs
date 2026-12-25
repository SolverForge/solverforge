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
        assert_eq!(a.current_index, 3);
        a.search_window(false);
        assert_eq!(a.score_history.len(), if adaptive { 10 } else { 8 });
        assert!(a.is_accepted(&current, &HardSoftScore::of(-1, 4), None));
        a.search_window(true);
        assert_eq!(a.score_history.len(), 8);
        let better = HardSoftScore::of(0, -100);
        a.step_ended(&better, None);
        assert!(a.score_history.iter().all(|s| *s == Some(better)));
    }
}
