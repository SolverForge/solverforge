use super::*;

#[test]
fn registration_is_structural_and_reuses_one_reached_source_binding() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_READS.store(0, Ordering::SeqCst);
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let config = SolverConfig {
        phases: vec![
            construction(ConstructionHeuristicType::ListCheapestInsertion),
            construction(ConstructionHeuristicType::ListCheapestInsertion),
        ],
        ..SolverConfig::default()
    };
    let executor = executor(&config);

    let (mut prepared, mut phases, bindings, providers) =
        CompiledRuntimePhaseRunner::try_new(executor)
            .expect("registration must not inspect a solve source")
            .into_prepared_parts();

    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(prepared.bound_list_source_count(), 0);
    let (first_catalog_index, second_catalog_index) = match phases.as_slice() {
        [PreparedRuntimePhase::Construction(PreparedConstruction::CheapestInsertion {
            slots: first,
            ..
        }), PreparedRuntimePhase::Construction(PreparedConstruction::CheapestInsertion {
            slots: second,
            ..
        })] => (first[0].catalog_index, second[0].catalog_index),
        _ => panic!("both configured phases should retain cheapest-insertion identity"),
    };
    assert_eq!(first_catalog_index, second_catalog_index);

    let first = match phases.remove(0) {
        PreparedRuntimePhase::Construction(construction) => construction,
        _ => panic!("first phase should be construction"),
    };
    let second = match phases.remove(0) {
        PreparedRuntimePhase::Construction(construction) => construction,
        _ => panic!("second phase should be construction"),
    };
    let input = plan(vec![1, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    assert!(execute_prepared_construction(
        &mut prepared,
        &first,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("first reached construction binds its source")
    .ran());
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 3);
    assert_eq!(prepared.bound_list_source_count(), 1);

    scope.mutate(|director| {
        director.working_solution_mut().routes[0].pop().unwrap();
    });
    assert!(execute_prepared_construction(
        &mut prepared,
        &second,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("second construction reuses its solve-owned binding")
    .ran());
    // Refresh validates the two retained keys and recovers only the removed element.
    assert_eq!(SOURCE_READS.load(Ordering::SeqCst), 4);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 6);
    assert_eq!(prepared.bound_list_source_count(), 1);

    scope.mutate(|director| {
        let plan = director.working_solution_mut();
        plan.elements = vec![7, 8];
        plan.routes[0].clear();
    });
    prepared.reset_list_source_bindings();
    assert_eq!(prepared.bound_list_source_count(), 0);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 6);
    assert!(execute_prepared_construction(
        &mut prepared,
        &first,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("the same prepared phase must rebind the changed source")
    .ran());
    assert_eq!(SOURCE_READS.load(Ordering::SeqCst), 6);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 8);
    assert_eq!(prepared.bound_list_source_count(), 1);
    let mut placed = assigned(scope.working_solution());
    placed.sort_unstable();
    assert_eq!(placed, [7, 8]);
}

#[test]
fn reached_construction_binds_the_current_source_once() {
    let _guard = reset_source_calls();
    let config = SolverConfig {
        phases: vec![construction(
            ConstructionHeuristicType::ListCheapestInsertion,
        )],
        ..SolverConfig::default()
    };
    let executor = executor(&config);

    let (mut prepared, mut phases, bindings, providers) =
        CompiledRuntimePhaseRunner::try_new(executor)
            .expect("preparation must not bind a source")
            .into_prepared_parts();
    let construction = match phases.remove(0) {
        PreparedRuntimePhase::Construction(construction) => construction,
        _ => panic!("configured list construction must prepare one construction node"),
    };
    let input = plan(vec![99, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
    assert!(execute_prepared_construction(
        &mut prepared,
        &construction,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("reached source should bind and execute")
    .ran());
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 3);
    assert!(scope
        .working_solution()
        .routes
        .iter()
        .flatten()
        .any(|value| *value == 99));
}

#[test]
fn prepared_construction_dispatches_the_canonical_clarke_wright_kernel() {
    let _guard = reset_source_calls();
    let config = SolverConfig {
        phases: vec![construction(ConstructionHeuristicType::ListClarkeWright)],
        ..SolverConfig::default()
    };
    let executor = executor(&config);

    let runner = CompiledRuntimePhaseRunner::try_new(executor).expect("CW registers structurally");
    let trace = runner.phase_plan_for_test(0);
    assert_eq!(
        trace.children[0].kind,
        "solverforge.runtime.construction.clarke_wright"
    );
    assert!(trace.children[0]
        .attributes
        .iter()
        .any(|a| a.key == "target_count" && a.value == "1"));
    let (mut prepared, mut phases, bindings, providers) = runner.into_prepared_parts();
    let construction = match phases.remove(0) {
        PreparedRuntimePhase::Construction(
            construction @ PreparedConstruction::ClarkeWright { .. },
        ) => construction,
        _ => panic!("configured CW must remain a distinct prepared construction node"),
    };
    let input = plan(vec![1, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
    assert!(execute_prepared_construction(
        &mut prepared,
        &construction,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("CW source binds only at its reached construction boundary")
    .ran());
    assert_eq!(
        scope.working_solution().routes.iter().flatten().count(),
        3,
        "the prepared branch runs CW construction rather than insertion substitution"
    );
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 3);
}

#[test]
fn kopt_registers_completion_metadata_without_binding_the_source_stream() {
    let _guard = reset_source_calls();
    let config = SolverConfig {
        phases: vec![construction(ConstructionHeuristicType::ListKOpt)],
        ..SolverConfig::default()
    };
    let executor = executor(&config);
    let CompiledRuntimePhase::Construction(
        crate::runtime::compiler::graph::CompiledConstruction::List { slots, .. },
    ) = &executor.graph().phases()[0]
    else {
        panic!("expected a list declaration")
    };
    assert_eq!(slots.len(), 1);
    let original_slots = slots.as_ptr();
    let (prepared, phases, _, _) = CompiledRuntimePhaseRunner::try_new(executor)
        .expect("K-opt reads existing routes and does not consume a source stream")
        .into_prepared_parts();
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(prepared.bound_list_source_count(), 0);
    assert_eq!(prepared.list_source_indices.len(), 1);
    assert!(matches!(
        &phases[0],
        PreparedRuntimePhase::Construction(PreparedConstruction::KOpt { slots, .. })
            if slots.len() == 1 && slots.as_ptr() == original_slots
    ));
}

#[test]
fn phase_terminated_construction_does_not_bind_a_source() {
    let _guard = reset_source_calls();
    let mut phase = construction(ConstructionHeuristicType::ListCheapestInsertion);
    let PhaseConfig::ConstructionHeuristic(config) = &mut phase else {
        unreachable!("construction helper must return a construction phase");
    };
    config.termination = Some(TerminationConfig {
        step_count_limit: Some(0),
        ..TerminationConfig::default()
    });
    let config = SolverConfig {
        phases: vec![phase],
        ..SolverConfig::default()
    };
    let executor = executor(&config);

    let (mut prepared, mut phases, bindings, providers) =
        CompiledRuntimePhaseRunner::try_new(executor)
            .expect("phase termination must not force source binding during preparation")
            .into_prepared_parts();
    let construction = match phases.remove(0) {
        PreparedRuntimePhase::Construction(construction) => construction,
        _ => panic!("configured phase should remain construction"),
    };
    let input = plan(vec![1, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    assert!(!execute_prepared_construction(
        &mut prepared,
        &construction,
        &bindings,
        &providers,
        false,
        None,
        &mut scope
    )
    .expect("an expired phase boundary should skip construction")
    .ran());
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(prepared.bound_list_source_count(), 0);
}
