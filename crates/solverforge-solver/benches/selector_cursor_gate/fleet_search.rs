// Unlike list_scored, carry the scheduler through successive committed steps.
// Compare each policy with itself across revisions, never against the other policy.
const FLEET_STEPS: u64 = 64;

fn fleet_search_runner(policy: solverforge_config::SearchPolicy) -> FleetRunner {
    use solverforge_config::{
        AcceptedCountForagerConfig, AcceptorConfig, ForagerConfig, TerminationConfig,
    };
    let mut config = solver_config(PhaseConfig::LocalSearch(LocalSearchConfig {
        search_policy: Some(policy),
        move_selector: Some(fleet_union()),
        acceptor: Some(AcceptorConfig::LateAcceptance(Default::default())),
        forager: Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
            limit: Some(8),
        })),
        termination: Some(TerminationConfig {
            step_count_limit: Some(FLEET_STEPS),
            ..Default::default()
        }),
        ..Default::default()
    }));
    config.move_thread_count = solverforge_config::MoveThreadCount::None;
    FleetRunner::compile(&mut config, fleet_context()).expect("fleet search must compile")
}

fn fleet_search_result(runner: &mut FleetRunner) -> (usize, u64) {
    let mut scope = SolverScope::new(fleet_director()).with_seed(SEED);
    scope.start_solving();
    runner.solve(&mut scope);
    let stats = scope.stats();
    assert_eq!(stats.moves_applied(), FLEET_STEPS);
    let mut hash = FNV_OFFSET;
    mix_u64(&mut hash, stats.moves_generated());
    mix_u64(&mut hash, stats.moves_accepted());
    for plan in [
        scope.working_solution(),
        scope.best_solution().expect("missing incumbent"),
    ] {
        for route in &plan.routes {
            mix(&mut hash, route.visits.len());
            for &visit in &route.visits {
                mix(&mut hash, visit);
            }
        }
    }
    let best = scope.best_score().expect("missing incumbent score");
    mix_u64(&mut hash, best.hard() as u64);
    mix_u64(&mut hash, best.soft() as u64);
    (stats.moves_evaluated() as usize, hash)
}

fn fleet_search(case: &str, policy: solverforge_config::SearchPolicy) {
    let compile = || fleet_search_runner(policy);
    let expected = fleet_search_result(&mut compile());
    assert!(expected.0 >= FLEET_STEPS as usize * 8);
    let mut runners = (0..iterations()).map(|_| compile()).collect::<Vec<_>>();
    emit(case, expected.0, || {
        let mut count = 0;
        let mut hash = FNV_OFFSET;
        for runner in &mut runners {
            let result = fleet_search_result(runner);
            assert_eq!(result, expected);
            count += result.0;
            mix_u64(&mut hash, result.1);
        }
        (count, hash, hash)
    });
}

fn fleet_static() {
    fleet_search("fleet_static", solverforge_config::SearchPolicy::Static);
}
fn fleet_adaptive() {
    fleet_search("fleet_adaptive", solverforge_config::SearchPolicy::Adaptive);
}

#[test]
fn fleet_policies_are_repeatable_and_distinct() {
    use solverforge_config::SearchPolicy;
    let outcome = |policy| {
        let solve = || fleet_search_result(&mut fleet_search_runner(policy));
        let result = solve();
        assert!(result.0 >= FLEET_STEPS as usize * 8);
        assert_eq!(result, solve());
        result
    };
    assert_ne!(
        outcome(SearchPolicy::Static),
        outcome(SearchPolicy::Adaptive)
    );
}
