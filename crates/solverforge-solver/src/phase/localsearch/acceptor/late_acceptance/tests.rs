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

fn improving_history(adaptive: bool) -> (LateAcceptanceAcceptor<Plan>, HardSoftScore) {
    let mut a = LateAcceptanceAcceptor::<Plan>::new(8);
    if adaptive {
        a.enable_adaptive_history();
    }
    let mut current = HardSoftScore::of(-1, 0);
    a.phase_started(&current);
    for i in 1..=11 {
        let next = HardSoftScore::of(-1, i);
        assert!(a.is_accepted(&current, &next, None));
        a.step_ended(&next, None);
        current = next;
    }
    a.search_window(true);
    (a, current)
}

#[test]
fn adaptive_history_preserves_clocks_and_reanchors_only_on_hard_gain() {
    for adaptive in [false, true] {
        let (mut a, current) = improving_history(adaptive);
        let start = HardSoftScore::of(-1, 0);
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
fn rejection_only_steps_resize_across_soft_and_hard_progress_against_fixed_history() {
    let soft = HardSoftScore::of(-1, 12);
    let hard = HardSoftScore::of(0, -100);
    for adaptive in [false, true] {
        let (mut a, mut current) = improving_history(adaptive);
        let mut steps = vec![HardSoftScore::of(-1, 0); 16];
        steps.extend((1..=11).map(|i| HardSoftScore::of(-1, i)));
        let mut lag = 8;
        let capacity = if adaptive { 16 } else { 8 };
        let allocation = a.score_history.as_ptr();
        // Each row closes one window. None means every trial was rejected,
        // so the completed step records the previous score exactly once.
        for (winner, adaptive_lag) in [
            (None, 10),
            (None, 12),
            (None, 14),
            (None, 16),
            (Some(soft), 14),
            (None, 16),
            (Some(hard), 8),
            (None, 10),
            (None, 12),
            (None, 14),
            (None, 16),
        ] {
            let cursor = a.current_index;
            let threshold = current.min(steps[steps.len() - lag]);
            for loss in 1..=3 {
                let trial = HardSoftScore::of(threshold.hard(), threshold.soft() - loss);
                assert!(!a.is_accepted(&current, &trial, None));
            }
            if let Some(next) = winner {
                // The same losing alternative distinguishes the two horizons,
                // including after the soft gain wrapped the physical ring.
                let alternative = HardSoftScore::of(-1, 3);
                let expected = alternative >= threshold;
                assert_eq!(expected, adaptive);
                assert_eq!(a.is_accepted(&current, &alternative, None), expected);
                assert!(a.is_accepted(&current, &next, None));
                assert_eq!(a.best_score, Some(current));
                assert_eq!(a.lag, lag);
                current = next;
            }
            assert_eq!(a.current_index, cursor);
            a.step_ended(&current, None);
            steps.push(current);
            if winner == Some(hard) {
                steps.fill(hard);
                lag = 8;
            }
            assert_eq!(a.lag, lag);
            a.search_window(winner.is_some());
            lag = if adaptive { adaptive_lag } else { 8 };
            assert_eq!(a.lag, lag);
            assert_eq!(a.current_index, (cursor + 1) % capacity);
            assert_eq!(a.score_history.len(), capacity);
            assert_eq!(a.score_history.as_ptr(), allocation);
            let (before, after) = a.score_history.split_at(a.current_index);
            let expected = &steps[steps.len() - capacity..];
            assert!(after
                .iter()
                .chain(before)
                .copied()
                .eq(expected.iter().copied().map(Some)));
        }
    }
}

#[test]
fn progress_only_control_uses_actual_calls_in_short_windows() {
    for (neutral, rejected, threshold) in [(1, 3, 2), (1, 2, 4), (2, 1, 4), (3, 1, 6)] {
        let (mut a, current) = improving_history(true);
        let start = HardSoftScore::of(-1, 0);
        for _ in 0..neutral {
            assert!(a.is_accepted(&current, &current, None));
        }
        for _ in 0..rejected {
            assert!(!a.is_accepted(&current, &start, None));
        }
        // Trials alone cannot close a window. An empty dry window cannot reuse it.
        assert_eq!(a.lag, 8);
        a.search_window(false);
        a.search_window(false);
        assert!(!a.is_accepted(&current, &HardSoftScore::of(-1, threshold - 1), None));
        assert!(a.is_accepted(&current, &HardSoftScore::of(-1, threshold), None));
    }
}

#[test]
fn step_budget_control_only_vetoes_widening_without_a_full_lag_left() {
    use crate::termination::{StepCountTermination, Termination};
    use crate::test_utils::{create_scope, TestSolution};
    use solverforge_core::score::SoftScore;

    for (limit, expected) in [(Some(20), false), (Some(21), true), (None, true)] {
        let mut scope = create_scope();
        if let Some(limit) = limit {
            StepCountTermination::new(limit).install_inphase_limits(&mut scope);
        }
        let mut arms = [(); 2].map(|_| LateAcceptanceAcceptor::<TestSolution>::new(8));
        let mut current = SoftScore::of(0);
        for a in &mut arms {
            a.enable_adaptive_history();
            a.phase_started(&current);
        }
        for i in 1..=11 {
            let next = SoftScore::of(i);
            for a in &mut arms {
                assert!(a.is_accepted(&current, &next, None));
                a.step_ended(&next, None);
            }
            scope.increment_step_count();
            current = next;
        }
        for a in &mut arms {
            a.search_window(true);
            for _ in 0..19 {
                assert!(!a.is_accepted(&current, &SoftScore::of(0), None));
            }
        }
        let [mut progress, mut budget] = arms;
        let previous = budget.lag;
        progress.search_window(false);
        budget.search_window(false);
        assert_eq!((progress.lag, budget.lag), (10, 10));

        // Experimental arm only: require room for a full widened lag in
        // completed steps. Rejected trials spend none of this budget.
        if scope
            .inphase_step_count_limit
            .is_some_and(|cap| cap.saturating_sub(scope.total_step_count()) < budget.lag as u64)
        {
            budget.lag = previous;
        }
        let candidate = SoftScore::of(2);
        assert!(progress.is_accepted(&current, &candidate, None));
        assert_eq!(budget.is_accepted(&current, &candidate, None), expected);
        assert!(budget.is_accepted(&current, &SoftScore::of(4), None));
    }
}

#[test]
fn cancelled_trial_and_rejection_only_step_use_different_history_clocks() {
    use crate::heuristic::selector::move_selector::ChangeMoveSelector;
    use crate::phase::localsearch::{
        resolve_evaluation_policy, solve_local_search_with_resources, FirstAcceptedForager,
        SelectorCursorSource,
    };
    use crate::scope::SolverScope;
    use crate::test_utils::{
        create_nqueens_descriptor, get_queen_row, set_queen_row, NQueensSolution, Queen,
    };
    use solverforge_config::MoveThreadCount;
    use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    static CANCEL: AtomicBool = AtomicBool::new(false);
    let mut a = LateAcceptanceAcceptor::<NQueensSolution>::new(8);
    a.enable_adaptive_history();
    for (row, trials, cancelled) in [(1, vec![-1], true), (2, vec![3, 4], false)] {
        CANCEL.store(false, SeqCst);
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "Distance"),
            ImpactType::Penalty,
            source(
                (|p: &NQueensSolution| p.queens.as_slice()) as fn(&NQueensSolution) -> &[Queen],
                ChangeSource::Descriptor(0),
            ),
            |_: &NQueensSolution, _: &Queen| true,
            |q: &Queen| SoftScore::of(q.row.unwrap().abs()),
            false,
        );
        let director = ScoreDirector::with_descriptor(
            NQueensSolution::with_rows(&[row]),
            (penalty,),
            create_nqueens_descriptor(),
            |p, _| p.queens.len(),
        );
        let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
        scope.start_solving();
        let selector = ChangeMoveSelector::simple(
            get_queen_row,
            |p, i, v, value| {
                // Cancel on undo, after the neutral trial has been scored.
                if p.queens[i].row == Some(-1) {
                    CANCEL.store(true, SeqCst);
                }
                set_queen_row(p, i, v, value);
            },
            0,
            0,
            "row",
            trials,
        );
        solve_local_search_with_resources(
            &mut SelectorCursorSource::new(selector),
            &mut (),
            &mut a,
            &mut FirstAcceptedForager::new(),
            Some(1),
            resolve_evaluation_policy(&MoveThreadCount::None),
            &mut scope,
        );
        assert_eq!(CANCEL.load(SeqCst), cancelled);
        let stats = scope.stats();
        assert_eq!(
            (stats.moves_evaluated(), stats.moves_accepted()),
            if cancelled { (1, 1) } else { (2, 0) }
        );
        assert_eq!(scope.stats().moves_applied(), 0);
        assert_eq!(scope.working_solution().queens[0].row, Some(row));
        assert_eq!(a.current_index, usize::from(!cancelled));
        let baseline = SoftScore::of(-row);
        assert!(a.score_history.iter().all(|s| *s == Some(baseline)));
        assert_eq!(a.lag, 8);
        // This selector has no scheduler windows. Close the sample explicitly.
        a.search_window(false);
        assert_eq!(a.lag, if cancelled { 6 } else { 10 });
        if cancelled {
            // A leaked neutral would dilute the next phase's two rejections.
            assert!(a.is_accepted(&baseline, &baseline, None));
        }
    }
}

#[test]
fn changing_lag_reads_actual_steps_across_wraps_and_restarts() {
    for nominal in 1usize..=17 {
        let mut a = LateAcceptanceAcceptor::<Plan>::new(nominal);
        a.enable_adaptive_history();
        let initial = HardSoftScore::of(-2, 0);
        a.phase_started(&initial);
        let allocation = a.score_history.as_ptr();
        let mut history = vec![initial; 2 * nominal];
        let mut lag = nominal;
        let delta = nominal.div_ceil(4);
        for i in 1..=512 {
            let cursor = a.current_index;
            let current = *history.last().unwrap();
            let threshold = current.min(history[history.len() - lag]);
            let below = HardSoftScore::of(current.hard(), threshold.soft() - 1);
            assert!(!a.is_accepted(&current, &below, None));
            assert!(a.is_accepted(&current, &threshold, None));
            let mode = (i / 9) % 3;
            for _ in 0..12 {
                let trial = if mode == 0 { below } else { current };
                assert_eq!(a.is_accepted(&current, &trial, None), mode != 0);
            }
            let next = match i {
                123 | 384 => HardSoftScore::of(current.hard() + 1, -100),
                _ if i % 4 == 0 => threshold,
                _ if i % 4 == 1 => current,
                _ => HardSoftScore::of(current.hard(), i),
            };
            assert!(a.is_accepted(&current, &next, None));
            assert_eq!(a.current_index, cursor);
            a.step_ended(&next, None);
            assert_eq!(a.current_index, (cursor + 1) % (2 * nominal));
            history.push(next);
            a.search_window(mode == 2);
            lag = match mode {
                _ if next.hard() != current.hard() => {
                    history.fill(next);
                    nominal
                }
                0 => (lag + delta).min(2 * nominal),
                1 => lag.saturating_sub(delta).max(nominal.div_ceil(2)),
                _ if lag > nominal => lag.saturating_sub(delta).max(nominal),
                _ => (lag + delta).min(nominal),
            };
            let (past, future) = a.score_history.split_at(a.current_index);
            let retained = &history[history.len() - 2 * nominal..];
            assert!(future
                .iter()
                .chain(past)
                .copied()
                .eq(retained.iter().copied().map(Some)));
            assert_eq!(a.lag, lag);
            assert_eq!(allocation, a.score_history.as_ptr());
        }
        a.phase_started(&initial);
        assert_eq!(a.lag, nominal);
        assert!(a.score_history.iter().all(|s| *s == Some(initial)));
        assert_eq!(allocation, a.score_history.as_ptr());
    }
}
