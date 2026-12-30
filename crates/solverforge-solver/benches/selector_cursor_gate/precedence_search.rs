// Machines are fleet routes; each column is a job visiting successive machines.
const PRECEDENCE_STEPS: u64 = 64;

fn precedence_duration(_: &FleetPlan, task: usize) -> usize {
    1 + task * 7 % 13
}

fn precedence_successors(plan: &FleetPlan, task: usize, out: &mut Vec<usize>) {
    let next = task + FLEET_VISITS_PER_ROUTE;
    if next < fleet_element_count(plan) {
        out.push(next);
    }
}

fn precedence_machine(_: &FleetPlan, task: usize) -> Option<usize> {
    Some(task / FLEET_VISITS_PER_ROUTE)
}

type PrecedenceSlot =
    ListVariableSlot<FleetPlan, usize, PositionDistanceMeter, PositionDistanceMeter>;

fn precedence_slot() -> PrecedenceSlot {
    let VariableSlot::List(slot) = fleet_slot() else {
        unreachable!()
    };
    slot.with_precedence_hooks(
        Some(|plan, task| precedence_duration(plan, *std::borrow::Borrow::<usize>::borrow(&task))),
        Some(|plan, task, out| {
            precedence_successors(plan, *std::borrow::Borrow::<usize>::borrow(&task), out)
        }),
    )
    .with_element_owner_fn(Some(|plan, task| precedence_machine(plan, *task)))
}

fn precedence_runner(slot: PrecedenceSlot) -> FleetRunner {
    use solverforge_config::{
        AcceptedCountForagerConfig, AcceptorConfig, ForagerConfig, SearchPolicy, TerminationConfig,
    };
    let context = SearchContext::new(
        fleet_descriptor(),
        RuntimeModel::new(vec![VariableSlot::List(slot)]),
        Some(SEED),
    )
    .expect("the machine queues must bind");
    let mut config = solver_config(PhaseConfig::LocalSearch(LocalSearchConfig {
        search_policy: Some(SearchPolicy::Adaptive),
        // An explicit precedence leaf opts out of adaptive critical-block priority.
        move_selector: None,
        acceptor: Some(AcceptorConfig::LateAcceptance(Default::default())),
        forager: Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
            limit: Some(8),
        })),
        termination: Some(TerminationConfig {
            step_count_limit: Some(PRECEDENCE_STEPS),
            ..Default::default()
        }),
        ..Default::default()
    }));
    config.move_thread_count = solverforge_config::MoveThreadCount::None;
    FleetRunner::compile(&mut config, context).expect("adaptive precedence search must compile")
}

fn precedence_result(runner: &mut FleetRunner) -> (usize, u64) {
    let constraints = solverforge_scoring::ListPrecedenceMakespanConstraint::new(
        solverforge_core::ConstraintRef::new("", "makespan"),
        0,
        fleet_element_count,
        precedence_duration,
        precedence_successors,
        fleet_entity_count,
        fleet_list_len,
        fleet_list_get,
    )
    .with_expected_owner(Some(precedence_machine));
    // Opposite queue orders serialize successive machines through each
    // previous machine's last job, leaving a known bottleneck to break.
    let mut queues = fleet_plan();
    for route in queues.routes.iter_mut().skip(1).step_by(2) {
        route.visits.reverse();
    }
    let serial_duration: i64 = (0..fleet_element_count(&queues))
        .map(|task| precedence_duration(&queues, task) as i64)
        .sum();
    let mut director =
        ScoreDirector::with_descriptor(queues, constraints, fleet_descriptor(), |plan, _| {
            plan.routes.len()
        });
    let initial = director.calculate_score();
    let timing = director
        .precedence_timing(0)
        .expect("missing forward timing");
    assert_eq!(timing.makespan, serial_duration);
    assert_eq!(timing.makespan, -initial.soft());
    assert_eq!(initial.hard(), 0);
    let mut scope = SolverScope::new(director).with_seed(SEED);
    scope.start_solving();
    runner.solve(&mut scope);
    let stats = scope.stats();
    assert_eq!(stats.moves_applied(), PRECEDENCE_STEPS);
    let best = scope.best_score().expect("missing incumbent score");
    assert_eq!(best.hard(), 0);
    assert!(best.soft() > initial.soft());
    let mut hash = FNV_OFFSET;
    mix_u64(&mut hash, stats.moves_generated());
    mix_u64(&mut hash, stats.moves_accepted());
    mix_u64(&mut hash, best.soft() as u64);
    for plan in [
        scope.working_solution(),
        scope.best_solution().expect("missing incumbent"),
    ] {
        for (machine, route) in plan.routes.iter().enumerate() {
            mix(&mut hash, route.visits.len());
            for &task in &route.visits {
                assert_eq!(precedence_machine(plan, task), Some(machine));
                mix(&mut hash, task);
            }
        }
    }
    (stats.moves_evaluated() as usize, hash)
}

fn precedence_adaptive() {
    let compile = || precedence_runner(precedence_slot());
    let expected = precedence_result(&mut compile());
    let mut runners = (0..iterations()).map(|_| compile()).collect::<Vec<_>>();
    emit("precedence_adaptive", expected.0, || {
        let mut count = 0;
        let mut hash = FNV_OFFSET;
        for runner in &mut runners {
            let result = precedence_result(runner);
            assert_eq!(result, expected);
            count += result.0;
            mix_u64(&mut hash, result.1);
        }
        (count, hash, hash)
    });
}

#[test]
fn precedence_adaptive_reopens_critical_analysis_and_repeats() {
    // Count only selector reads, not the scoring graph's own duration calls.
    static OPENINGS: AtomicUsize = AtomicUsize::new(0);
    let run = || {
        let mut slot = precedence_slot();
        slot.precedence_duration_fn = Some(|plan, task| {
            let task = *std::borrow::Borrow::<usize>::borrow(&task);
            if task == 0 {
                OPENINGS.fetch_add(1, Ordering::Relaxed);
            }
            precedence_duration(plan, task)
        });
        let mut runner = precedence_runner(slot);
        let result = precedence_result(&mut runner);
        let openings = OPENINGS.swap(0, Ordering::Relaxed);
        assert!(openings > 1);
        assert!(result.0 > PRECEDENCE_STEPS as usize);
        (result, openings)
    };
    assert_eq!(run(), run());
}
