use super::*;

fn first(score: fn(&Plan) -> HardSoftScore) -> Vec<Vec<usize>> {
    let plan = Plan {
        elements: vec![0, 1],
        routes: vec![vec![], vec![]],
        pinned_element: None,
        score: None,
    };
    let mut scope = SolverScope::new(director(plan, score));
    scope.start_solving();
    scope.inphase_step_count_limit = Some(1);
    phase().solve(&mut scope);
    scope.working_solution().routes.clone()
}
#[test]
fn full_width_regret_is_not_a_score_subtraction() {
    let result = first(|p| {
        HardSoftScore::of(
            0,
            match (p.routes[0].first(), p.routes[1].first()) {
                (Some(0), _) => i64::MAX,
                (_, Some(0)) => 0,
                (Some(1), _) => 1,
                (_, Some(1)) => i64::MIN,
                _ => 0,
            },
        )
    });
    assert_eq!(result, [vec![1], vec![]]);
}
#[test]
fn lower_level_breaks_equal_hard_gaps() {
    let result = first(|p| match (p.routes[0].first(), p.routes[1].first()) {
        (Some(0), _) => HardSoftScore::of(0, 100),
        (_, Some(0)) => HardSoftScore::of(-1, 99),
        (Some(1), _) => HardSoftScore::of(0, 2),
        (_, Some(1)) => HardSoftScore::of(-1, 0),
        _ => HardSoftScore::ZERO,
    });
    assert_eq!(result, [vec![1], vec![]]);
}
fn limited(steps: u64, score: fn(&Plan) -> HardSoftScore) -> Vec<Vec<usize>> {
    let plan = Plan {
        elements: vec![0, 1, 2],
        routes: vec![vec![], vec![]],
        pinned_element: None,
        score: None,
    };
    let mut scope = SolverScope::new(director(plan, score));
    scope.start_solving();
    scope.inphase_step_count_limit = Some(steps);
    phase()
        .with_element_owner_fn(Some(|_, e| (*e == 2).then_some(1)))
        .solve(&mut scope);
    scope.working_solution().routes.clone()
}
#[test]
fn cancellation_before_a_pinned_owner_discards_the_prior_trial() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    let plan = Plan {
        elements: vec![0, 1],
        routes: vec![vec![], vec![1]],
        pinned_element: Some(1),
        score: None,
    };
    let mut director = pinned_director(plan);
    director.score_fn = |plan| {
        if !plan.routes[0].is_empty() {
            CANCEL.store(true, Ordering::SeqCst);
        }
        HardSoftScore::ZERO
    };
    let mut scope = SolverScope::new(director).with_terminate(Some(&CANCEL));
    scope.start_solving();
    phase().solve(&mut scope);
    assert_eq!(scope.stats().moves_evaluated(), 1);
    assert_eq!(scope.stats().moves_applied(), 0);
    assert_eq!(scope.working_solution().routes, [vec![], vec![1]]);
    assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
}

#[test]
fn singleton_option_is_urgent() {
    let routes = limited(1, |p| {
        HardSoftScore::of(0, if p.routes[0].is_empty() { -100 } else { 100 })
    });
    assert_eq!(routes, [vec![], vec![2]]);
}
#[test]
fn stale_runner_up_is_refreshed() {
    // Before 2 is placed, 0 has the larger gap (10 vs 4). Afterward
    // its new runner-up on owner 1 scores 9, so 1 becomes urgent.
    let routes = limited(2, |p| {
        HardSoftScore::of(
            0,
            match (p.routes[0].as_slice(), p.routes[1].as_slice()) {
                ([0], _) => 10,
                ([1], _) => 4,
                ([], [0, 2]) => 9,
                _ => 0,
            },
        )
    });
    assert_eq!(routes, [vec![1], vec![2]]);
}

#[test]
fn populated_owner_charges_existing_positions_at_both_work_cutoffs() {
    // One extra existing element crosses the full-regret trial budget
    // (15,580 -> 16,400), then the best-insertion work budget
    // (39,900 -> 40,100 trials multiplied by 200 pending elements).
    for (existing, pending, trials) in [
        (5, 40, 15_580),
        (6, 40, 1_060),
        (99, 200, 39_900),
        (100, 200, 200),
    ] {
        let count = existing + pending;
        let plan = Plan {
            elements: (0..count).collect(),
            routes: vec![(0..existing).collect()],
            pinned_element: None,
            score: None,
        };
        let mut scope = SolverScope::new(director(plan, zero_score));
        scope.start_solving();
        phase()
            .with_element_owner_fn(Some(single_owner))
            .solve(&mut scope);
        assert_eq!(
            scope.stats().moves_evaluated(),
            trials,
            "existing={existing}"
        );
        let route = &scope.working_solution().routes[0];
        assert!(route
            .iter()
            .copied()
            .filter(|&v| v < existing)
            .eq(0..existing));
        let mut placed = assigned(scope.working_solution());
        placed.sort_unstable();
        assert!(placed.into_iter().eq(0..count));
    }
}

#[test]
fn blocked_frontier_does_not_append_already_placed_entries() {
    let plan = Plan {
        elements: (0..49).collect(),
        routes: vec![vec![], vec![48]],
        pinned_element: Some(48),
        score: None,
    };
    let mut scope = SolverScope::new(pinned_director(plan));
    scope.start_solving();
    phase()
        .with_element_owner_fn(Some(|_, &element| Some(usize::from(element >= 47))))
        .with_precedence_hooks(Some(unit_duration), Some(|_, _, _| {}))
        .solve(&mut scope);
    // Only 47 is blocked. The completion gate owns that failure.
    let routes = &scope.working_solution().routes;
    assert_eq!(routes[1], [48]);
    assert_eq!(routes[0].len(), 47);
    let mut placed = routes[0].to_vec();
    placed.sort_unstable();
    assert!(placed.into_iter().eq(0..47));
    assert_eq!(scope.stats().moves_applied(), 47);
}

#[test]
fn frontier_and_oversized_dispatch_read_each_duration_once() {
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    for count in [47, 100] {
        let plan = Plan {
            elements: (0..count).collect(),
            routes: vec![vec![]],
            pinned_element: None,
            score: None,
        };
        let mut scope = SolverScope::new(director(plan, zero_score));
        scope.start_solving();
        scope.inphase_step_count_limit = Some(1);
        READS.set(0);
        phase()
            .with_element_owner_fn(Some(single_owner))
            .with_precedence_hooks(
                Some(|_, _| {
                    READS.set(READS.get() + 1);
                    1
                }),
                Some(|_, _, _| {}),
            )
            .solve(&mut scope);
        assert_eq!(scope.working_solution().routes[0].len(), 1);
        assert_eq!(
            scope.terminal_reason(),
            SolverTerminalReason::TerminatedByConfig
        );
        assert_eq!(READS.get(), count);
    }
}

#[test]
fn cancellation_during_precedence_setup_stops_before_scoring_or_dispatch() {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    for restricted in [false, true] {
        for on_duration in [false, true] {
            let count = GENERATION_POLL_INTERVAL * 3;
            let plan = Plan {
                elements: (0..count).collect(),
                routes: vec![vec![]],
                pinned_element: None,
                score: None,
            };
            CANCEL.store(false, Ordering::SeqCst);
            READS.set(0);
            let mut scope =
                SolverScope::new(director(plan, zero_score)).with_terminate(Some(&CANCEL));
            scope.start_solving();
            let mut construction = phase();
            if restricted {
                construction = construction.with_element_owner_fn(Some(single_owner));
            }
            fn request_stop() {
                READS.set(READS.get() + 1);
                CANCEL.store(true, Ordering::SeqCst);
            }
            construction
                .with_precedence_hooks(
                    Some(if on_duration {
                        |_, _| {
                            request_stop();
                            1
                        }
                    } else {
                        unit_duration
                    }),
                    Some(if on_duration {
                        |_, _, _| panic!("successors after cancellation")
                    } else {
                        |_, _, _| request_stop()
                    }),
                )
                .solve(&mut scope);
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert_eq!(scope.stats().moves_evaluated(), 0);
            assert!(scope.working_solution().routes[0].is_empty());
            assert!(
                (1..=GENERATION_POLL_INTERVAL).contains(&READS.get()),
                "{} callbacks",
                READS.get()
            );
        }
    }
}

#[test]
fn construction_keys_are_read_once_and_stop_before_insertion() {
    use crate::phase::control::GENERATION_POLL_INTERVAL;
    use std::sync::atomic::{AtomicBool, Ordering};
    static CANCEL: AtomicBool = AtomicBool::new(false);
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    for cancel in [false, true] {
        let count = if cancel {
            GENERATION_POLL_INTERVAL * 3
        } else {
            6
        };
        let plan = Plan {
            elements: (0..count).rev().collect(),
            routes: vec![vec![]],
            pinned_element: None,
            score: None,
        };
        CANCEL.store(false, Ordering::SeqCst);
        READS.set(0);
        let mut scope = SolverScope::new(director(plan, zero_score)).with_terminate(Some(&CANCEL));
        scope.start_solving();
        scope.inphase_step_count_limit = Some(1);
        phase()
            .with_order_key(|plan, value| {
                READS.set(READS.get() + 1);
                if plan.elements.len() > GENERATION_POLL_INTERVAL {
                    CANCEL.store(true, Ordering::SeqCst);
                }
                (value % 2) as i64
            })
            .solve(&mut scope);
        if cancel {
            assert_eq!(scope.terminal_reason(), SolverTerminalReason::Cancelled);
            assert_eq!(scope.stats().moves_evaluated(), 0);
            assert!((1..=GENERATION_POLL_INTERVAL).contains(&READS.get()));
        } else {
            // Of the even elements 4, 2, 0, the first declared wins ties.
            assert_eq!(scope.working_solution().routes[0], [4]);
            assert_eq!(READS.get(), count);
        }
    }
}
