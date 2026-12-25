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
    let mut runner = CompiledRuntimeRunner::compile(
        &cfg,
        with_repairs(vec![ConflictRepair::new("empty", |_, _| vec![])]),
    )
    .unwrap();
    let mut scope = SolverScope::new(ShiftDirector::new(vec![Some(0); 64])).with_seed(7);
    enable_work_trace(&mut scope);
    scope.start_solving();
    runner.solve(&mut scope);
    scope
        .stats()
        .snapshot()
        .candidate_trace
        .unwrap()
        .choices
        .remove(0)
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
    assert_eq!(baseline, solve(cfg));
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
