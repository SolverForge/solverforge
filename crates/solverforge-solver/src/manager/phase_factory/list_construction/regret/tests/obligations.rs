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
