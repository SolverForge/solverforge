use super::*;
use solverforge_config::{
    MoveThreadCount, SearchPolicy, UnionMoveSelectorConfig, UnionSelectionOrder,
};

fn union_config(order: UnionSelectionOrder) -> SolverConfig {
    let mut cfg = config();
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(48);
    phase.forager = Some(ForagerConfig::FirstAccepted {});
    phase.move_selector = Some(MoveSelectorConfig::UnionMoveSelector(
        UnionMoveSelectorConfig {
            selection_order: order,
            selectors: vec![
                MoveSelectorConfig::ChangeMoveSelector(Default::default()),
                branch("empty"),
            ],
            ..Default::default()
        },
    ));
    cfg
}

fn solve(cfg: SolverConfig) -> crate::stats::choice::WorkReport {
    run_observed(cfg).0
}

fn run_observed(cfg: SolverConfig) -> (crate::stats::choice::WorkReport, Vec<Option<usize>>) {
    let mut runner = CompiledRuntimeRunner::compile(
        &cfg,
        with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
    )
    .unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(7);
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    (
        scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0),
        scope.working_solution().workers.clone(),
    )
}

#[test]
fn toml_adaptation_changes_consumed_choices() {
    let cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    let frozen = solve(cfg.clone());
    let mut parsed = SolverConfig::from_toml_str(&format!(
        "search_policy = \"adaptive\"\n{}",
        cfg.canonical_toml()
    ))
    .unwrap();
    assert_eq!(parsed.search_policy, Some(SearchPolicy::Adaptive));
    let learned = solve(parsed.clone());
    assert_eq!(learned.commits, 48);
    assert_eq!(learned.updates[0], (2, vec![3, 2]));
    assert_eq!(learned.updates[8], (2, vec![71613, 52237]));
    assert_ne!(learned.consumed, frozen.consumed);
    parsed.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(parsed);
    assert_eq!(parallel.updates, learned.updates);
    assert_eq!(parallel.consumed, learned.consumed);
}

#[test]
fn explicit_round_robin_remains_exact() {
    let mut cfg = union_config(UnionSelectionOrder::RoundRobin);
    // Auto calibrates from elapsed time. Compare all counters, including
    // discarded speculative work, under the same dispatch policy.
    cfg.move_thread_count = MoveThreadCount::None;
    let baseline = solve(cfg.clone());
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Adaptive);
    let result = CompiledRuntimeRunner::compile(
        &cfg,
        with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
    );
    assert!(result.is_err());
    cfg.search_policy = Some(SearchPolicy::Static);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.search_policy = None;
    assert_eq!(baseline, solve(cfg.clone()));
    cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(cfg.clone());
    cfg.search_policy = None;
    assert_eq!(parallel, solve(cfg.clone()));
    assert_eq!(parallel.consumed, baseline.consumed);
    cfg.move_thread_count = MoveThreadCount::Auto;
    assert_eq!(solve(cfg).consumed, baseline.consumed);
}
#[test]
fn both_live_branches_receive_fractional_credit() {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(SearchPolicy::Static);
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.search_policy = Some(SearchPolicy::Adaptive);
    let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
        unreachable!()
    };
    u.selectors[1] = u.selectors[0].clone();
    let report = solve(SolverConfig::from_toml_str(&cfg.canonical_toml()).unwrap());
    assert_eq!(report.updates[8], (2, vec![67224, 63785]));
    cfg.move_thread_count = MoveThreadCount::Count(2.try_into().unwrap());
    let parallel = solve(cfg);
    assert_eq!(parallel.updates, report.updates);
    assert_eq!(parallel.consumed, report.consumed);
}
#[test]
fn single_group_changes_family_share() {
    use crate::builder::context::scalar::group::bind_scalar_groups;
    use crate::planning::ScalarGroup;
    let mut cfg = SolverConfig::from_toml_str(
        r#"
random_seed = 7
search_policy = "adaptive"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 80
"#,
    )
    .unwrap();
    let mut serial = None;
    for threads in [
        MoveThreadCount::None,
        MoveThreadCount::Count(2.try_into().unwrap()),
    ] {
        cfg.move_thread_count = threads;
        let slot = shift_slot().with_candidate_values(|plan, _, _| &plan.candidates);
        let groups = bind_scalar_groups(
            vec![ScalarGroup::assignment(
                "assignment",
                ScalarTarget::from_descriptor_index(0, "worker"),
            )
            .with_required_entity(|_: &Shifts, _| true)],
            &[slot],
        );
        let model = RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
        let context: SearchContext<Shifts, usize, Meter, Meter> =
            SearchContext::new(descriptor(), model, Some(7)).unwrap();
        let mut runner = CompiledRuntimeRunner::compile(&cfg, context).unwrap();
        let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 18])).with_seed(7);
        enable_work_trace(&mut scope);
        scope.start_solving();
        runner.solve(&mut scope);
        let report = scope
            .stats()
            .snapshot()
            .candidate_trace
            .unwrap()
            .choices
            .remove(0);
        assert!(report
            .updates
            .iter()
            .any(|(_, weights)| weights.windows(2).any(|p| p[0] != p[1])));
        if let Some((updates, consumed)) = serial.take() {
            assert_eq!(report.updates, updates);
            assert_eq!(report.consumed, consumed);
        }
        serial = Some((report.updates, report.consumed));
    }
}
#[test]
fn learned_turn_reaches_commit() {
    let mut cfg = union_config(UnionSelectionOrder::StratifiedRandom);
    cfg.search_policy = Some(SearchPolicy::Adaptive);
    cfg.move_thread_count = MoveThreadCount::None;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    let Some(MoveSelectorConfig::UnionMoveSelector(u)) = &mut phase.move_selector else {
        unreachable!()
    };
    u.selectors[1] = MoveSelectorConfig::ChangeMoveSelector(solverforge_config::ChangeMoveConfig {
        selection_order: Some(SelectionOrder::Original),
        ..Default::default()
    });
    u.weights = vec![2, 1];
    u.weighting = solverforge_config::UnionWeighting::Fixed;
    phase.termination.as_mut().unwrap().step_count_limit = Some(14);
    let before = run_observed(cfg.clone()).1;
    let PhaseConfig::LocalSearch(phase) = &mut cfg.phases[0] else {
        unreachable!()
    };
    phase.termination.as_mut().unwrap().step_count_limit = Some(15);
    let (report, after) = run_observed(cfg);
    let changed: Vec<_> = before
        .iter()
        .zip(&after)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .collect();
    assert_eq!(changed, vec![(46, (&Some(1), &Some(2)))]);
    let winners: Vec<_> = report
        .consumed
        .iter()
        .filter(|e| e.0 == 2 && matches!(e.4, crate::stats::choice::Trial::Retain(_)))
        .map(|e| e.1)
        .collect();
    // With feedback disconnected the same update is recorded, but the
    // ordered branch wins step 15 and changes row zero instead.
    assert_eq!(report.updates.first(), Some(&(2, vec![3, 1])));
    assert_eq!(winners, [0; 15]);
    assert_eq!(winners.len() as u64, report.commits);
}
