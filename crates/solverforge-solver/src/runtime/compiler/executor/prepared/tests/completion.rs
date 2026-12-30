use super::super::super::completion::require_mandatory_completion;
use super::*;
use crate::manager::SolverRuntime;
use crate::realtime::problem_change::ClosureProblemChange;

#[test]
fn cancellation_retains_complete_working_solution_over_better_incomplete_best() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let config = SolverConfig {
        phases: vec![construction(ConstructionHeuristicType::ListClarkeWright)],
        ..SolverConfig::default()
    };
    let executor = executor(&config);
    let bindings = executor.graph().default_bindings().clone();
    let mut execution = executor
        .instantiate()
        .expect("Clarke-Wright runtime execution prepares");
    let best_solution_events = Arc::new(AtomicUsize::new(0));
    let observed_events = Arc::clone(&best_solution_events);
    let incomplete = plan(vec![1, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(incomplete.clone(), descriptor(), |plan, _| {
        entity_count(plan)
    });
    let mut scope = SolverScope::new_with_callback(
        director,
        move |progress: SolverProgressRef<'_, Plan>| {
            if progress.kind == SolverProgressKind::BestSolution {
                observed_events.fetch_add(1, Ordering::SeqCst);
            }
        },
        None,
        None,
    );
    scope.defer_best_solution_publication();
    scope.set_best_solution(incomplete, SoftScore::of(1));
    scope.mutate(|director| director.working_solution_mut().routes = vec![vec![1, 2, 3]]);
    scope.mark_cancelled();
    let mut completion_published = false;

    assert!(!publish_if_mandatory_complete(
        &mut execution,
        &bindings,
        executor.graph().context().model().providers(),
        &mut completion_published,
        0,
        &mut scope,
    )
    .expect("cancellation completion check succeeds"));

    assert_eq!(
        scope.terminal_reason(),
        crate::manager::SolverTerminalReason::Cancelled
    );
    assert_eq!(
        scope
            .best_solution()
            .expect("complete working state replaces incomplete prior best")
            .routes,
        vec![vec![1, 2, 3]]
    );
    assert_eq!(best_solution_events.load(Ordering::SeqCst), 0);
}

#[test]
fn pending_problem_change_defers_the_completion_gate_instead_of_failing() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let config = SolverConfig {
        phases: vec![construction(ConstructionHeuristicType::ListClarkeWright)],
        ..SolverConfig::default()
    };
    let executor = executor(&config);
    let bindings = executor.graph().default_bindings().clone();
    let mut execution = executor
        .instantiate()
        .expect("Clarke-Wright runtime execution prepares");
    let director = ScoreDirector::simple(plan(vec![1, 2, 3], vec![Vec::new()]), descriptor(), {
        |plan, _| entity_count(plan)
    });
    let runtime = SolverRuntime::detached();
    let mut scope = SolverScope::new(director).with_runtime(Some(runtime));
    scope.start_solving();
    runtime
        .submit_problem_change_for_test(Box::new(ClosureProblemChange::<Plan, _>::new(
            "pending",
            |_| {},
        )))
        .expect("solving job accepts a change");
    let mut completion_published = false;

    assert!(!require_mandatory_completion(
        &mut execution,
        &bindings,
        executor.graph().context().model().providers(),
        &mut completion_published,
        0,
        &mut scope,
    )
    .expect("an interrupted pass is not a completion failure"));

    assert!(scope.take_problem_changes().is_some());
    assert!(require_mandatory_completion(
        &mut execution,
        &bindings,
        executor.graph().context().model().providers(),
        &mut completion_published,
        0,
        &mut scope,
    )
    .is_err());
}

#[test]
fn generated_completion_borrows_routes_and_leaves_transferred_payloads_vacant() {
    use super::super::super::completion::unresolved_mandatory_work;
    use crate::builder::context::RuntimeListElement;

    let _guard = reset_source_calls();
    let mut slot = list_slot()
        .with_list_field(|plan, owner| &plan.routes[owner])
        .with_generated_list_access();
    slot.assigned_elements = |_| panic!("completion materialized the assigned stream");
    // Values need not be their declaration keys, even with direct list access.
    slot.index_to_element = |_, index| index + 1000;
    slot.element_source_key = |_, value| value - 1000;
    let model = RuntimeModel::new(vec![VariableSlot::List(slot)]);
    let context = SearchContext::new(descriptor(), model, None).unwrap();
    let graph = compile_runtime_graph(
        SolverConfig::default(),
        RuntimeGraphInput::new(context, NoDynamicExtensions),
    )
    .unwrap();
    let executor = CompiledRuntimeExecutor::new(graph);
    let bindings = executor.graph().default_bindings();
    let providers = executor.graph().context().model().providers();
    let mut execution = executor.instantiate().unwrap();
    let mut input = plan((0..500).collect(), vec![vec![], vec![]]);
    let check = |execution: &mut _, input: &Plan| {
        unresolved_mandatory_work(execution, bindings, providers, 0, input).unwrap()
    };
    assert!(check(&mut execution, &input)
        .unwrap()
        .contains("500 unassigned"));
    let prepared = PreparedListSlot::new(0, 0);
    let source = execution.bound_list_source_mut(prepared);
    assert_eq!(source.hashed_key_capacity(), 0);
    for index in 0..500 {
        let RuntimeListElement::Static(value) = source.take(index) else {
            unreachable!()
        };
        input.routes[index % 2].push(value);
    }
    assert!(check(&mut execution, &input).is_none());
    let removed = input.routes[1].pop().unwrap();
    assert!(check(&mut execution, &input)
        .unwrap()
        .contains("1 unassigned"));
    assert_eq!(removed, 1499);
    execution
        .bound_list_source_mut(prepared)
        .put(removed - 1000, RuntimeListElement::Static(removed));
}

#[test]
fn completion_revalidates_sparse_assignments_and_rebinds_after_changes() {
    use crate::builder::context::ListConstructionKernelError::*;
    use RuntimeInstantiationErrorKind::{SourceBinding, SourceRefresh};

    let _guard = reset_source_calls();
    let executor = executor(&SolverConfig::default());
    let mut execution = executor.instantiate().unwrap();
    let slot = executor.graph().default_bindings().list_slots[0]
        .bind(executor.graph().context().model().providers());
    let mut input = plan(vec![0, usize::MAX, 2, 1], vec![vec![2, 1], vec![0, 0]]);
    let mut count = |input: &Plan| execution.current_list_unassigned_count(3, &slot, input);
    assert!(matches!(
        count(&input).unwrap_err().kind,
        SourceBinding {
            error: DuplicateAssignedElement {
                source_index: 0,
                first_assigned_occurrence: 2,
                duplicate_assigned_occurrence: 3
            },
            ..
        }
    ));
    input.routes[1][1] = usize::MAX;
    assert_eq!(count(&input).unwrap(), 0);
    input.routes[1][1] = 1;
    assert!(matches!(
        count(&input).unwrap_err().kind,
        SourceRefresh {
            error: DuplicateAssignedElement {
                source_index: 3,
                first_assigned_occurrence: 1,
                duplicate_assigned_occurrence: 3
            },
            ..
        }
    ));
    input.routes[1][1] = 3;
    assert!(matches!(
        count(&input).unwrap_err().kind,
        SourceRefresh {
            error: AssignedElementNotDeclared {
                assigned_occurrence: 3
            },
            ..
        }
    ));
    execution.reset_list_source_bindings();
    input.elements = vec![0, 1, 4, 1];
    assert!(matches!(
        execution
            .current_list_unassigned_count(4, &slot, &input)
            .unwrap_err()
            .kind,
        SourceBinding {
            error: DuplicateDeclaredElement {
                first_source_index: 1,
                duplicate_source_index: 3
            },
            ..
        }
    ));
    input.elements = vec![0, 1, 2, 3];
    assert_eq!(
        execution
            .current_list_unassigned_count(4, &slot, &input)
            .unwrap(),
        0
    );
}
