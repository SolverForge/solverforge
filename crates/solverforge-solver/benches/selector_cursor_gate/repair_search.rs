// Keep the full set of active routes inside the bounded repartition region.
// A small fleet also reaches a plateau within the fixed step budget.
const REPAIR_ROUTES: usize = 3;
const REPAIR_STEPS: u64 = 128;

thread_local! {
    static REPAIR_PROBES: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn repair_distance<const COUNT: bool>(plan: &FleetPlan, _: usize, a: usize, b: usize) -> i64 {
    if COUNT {
        let (distances, checks) = REPAIR_PROBES.get();
        REPAIR_PROBES.set((distances + 1, checks));
    }
    // Route hooks use list values directly. Reserve the first unused value
    // for the depot and translate both endpoints to fleet_travel's numbering.
    let node = |v| if v == plan.customers.len() { 0 } else { v + 1 };
    fleet_travel(node(a), node(b))
}

fn repair_feasible<const COUNT: bool>(_: &FleetPlan, _: usize, visits: &[usize]) -> bool {
    if COUNT {
        let (distances, checks) = REPAIR_PROBES.get();
        REPAIR_PROBES.set((distances, checks + 1));
    }
    visits.iter().copied().map(fleet_demand).sum::<i64>() <= FLEET_CAPACITY
}

fn repair_runner<const COUNT: bool>() -> FleetRunner {
    use solverforge_config::{
        AcceptedCountForagerConfig, AcceptorConfig, ForagerConfig, MoveThreadCount, SearchPolicy,
        TerminationConfig,
    };
    let VariableSlot::List(mut slot) = fleet_slot() else {
        unreachable!()
    };
    slot.route_get_fn = Some(|plan, owner| plan.routes[owner].visits.to_vec());
    slot.route_set_fn = Some(|plan, owner, visits| plan.routes[owner].visits = visits);
    slot.route_depot_fn = Some(|plan, _| plan.customers.len());
    slot.route_distance_fn = Some(repair_distance::<COUNT>);
    slot.route_feasible_fn = Some(repair_feasible::<COUNT>);
    let slot = slot.with_list_field(|plan, owner| &plan.routes[owner].visits);
    let context = SearchContext::new(
        fleet_descriptor(),
        RuntimeModel::new(vec![VariableSlot::List(slot)]),
        Some(SEED),
    )
    .expect("strict fleet routes must bind");
    let mut config = solver_config(PhaseConfig::LocalSearch(LocalSearchConfig {
        search_policy: Some(SearchPolicy::Adaptive),
        move_selector: None,
        acceptor: Some(AcceptorConfig::LateAcceptance(Default::default())),
        forager: Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
            limit: Some(8),
        })),
        termination: Some(TerminationConfig {
            step_count_limit: Some(REPAIR_STEPS),
            ..Default::default()
        }),
        ..Default::default()
    }));
    config.move_thread_count = MoveThreadCount::None;
    FleetRunner::compile(&mut config, context).expect("adaptive repair search must compile")
}

fn repair_result(runner: &mut FleetRunner) -> (usize, u64) {
    let mut plan = fleet_plan();
    plan.routes.truncate(REPAIR_ROUTES);
    plan.customers
        .truncate(REPAIR_ROUTES * FLEET_VISITS_PER_ROUTE);
    let director =
        ScoreDirector::with_descriptor(plan, fleet_constraints(), fleet_descriptor(), |plan, _| {
            plan.routes.len()
        });
    let mut scope = SolverScope::new(director).with_seed(SEED);
    scope.start_solving();
    runner.solve(&mut scope);
    let stats = scope.stats();
    assert_eq!(stats.moves_applied(), REPAIR_STEPS);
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
    assert_eq!(best.hard(), 0);
    mix_u64(&mut hash, best.soft() as u64);
    (stats.moves_evaluated() as usize, hash)
}

fn repair_reference() -> (usize, u64) {
    let mut runner = repair_runner::<true>();
    REPAIR_PROBES.set((0, 0));
    let result = repair_result(&mut runner);
    // Only escape repartition uses the route metric in this local search;
    // ordinary nearby selection uses PositionDistanceMeter instead.
    let (distances, checks) = REPAIR_PROBES.get();
    assert!(
        distances > 0 && checks > 0,
        "strict repartition was not exercised"
    );
    result
}

fn repair_adaptive() {
    let expected = repair_reference();
    let mut runners = (0..iterations())
        .map(|_| repair_runner::<false>())
        .collect::<Vec<_>>();
    emit("repair_adaptive", expected.0, || {
        let mut count = 0;
        let mut hash = FNV_OFFSET;
        for runner in &mut runners {
            let result = repair_result(runner);
            assert_eq!(result, expected);
            count += result.0;
            mix_u64(&mut hash, result.1);
        }
        (count, hash, hash)
    });
}

#[test]
fn repair_adaptive_reaches_strict_repartition_and_repeats() {
    let expected = repair_reference();
    let probes = REPAIR_PROBES.get();
    assert_eq!(repair_result(&mut repair_runner::<false>()), expected);
    assert_eq!(REPAIR_PROBES.get(), probes);
}
