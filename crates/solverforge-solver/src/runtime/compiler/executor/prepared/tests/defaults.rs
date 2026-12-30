use super::super::super::{
    default_construction::with_default_construction, execute::BorrowedConstruction,
};
use super::*;
use crate::runtime::compiler::graph::ListConstructionKind;

#[test]
fn fully_counted_default_rejects_duplicate_assigned_source_key() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let (mut prepared, mut phases, bindings) =
        CompiledRuntimePhaseRunner::try_new(executor(&SolverConfig::default()))
            .expect("structural preparation must not validate a source")
            .into_prepared_parts();
    let default = match phases.remove(0) {
        PreparedRuntimePhase::DefaultRuntime(default) => default,
        _ => panic!("omitted configuration must retain one unresolved default node"),
    };
    let input = plan(vec![7, 8], vec![vec![7, 7]]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    let error =
        execute_prepared_default_construction(&mut prepared, &default, &bindings, &[], &mut scope)
            .expect_err("equal raw counts must not hide a duplicate assigned source key");
    assert!(matches!(
        error.kind,
        RuntimeInstantiationErrorKind::SourceBinding {
            error: crate::builder::context::ListConstructionKernelError::DuplicateAssignedElement {
                source_index: 0,
                first_assigned_occurrence: 0,
                duplicate_assigned_occurrence: 1,
            },
            ..
        }
    ));
    assert_eq!(prepared.bound_list_source_count(), 0);
}

#[test]
fn fully_counted_default_rejects_undeclared_assigned_source_key() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let (mut prepared, mut phases, bindings) =
        CompiledRuntimePhaseRunner::try_new(executor(&SolverConfig::default()))
            .expect("structural preparation must not validate a source")
            .into_prepared_parts();
    let default = match phases.remove(0) {
        PreparedRuntimePhase::DefaultRuntime(default) => default,
        _ => panic!("omitted configuration must retain one unresolved default node"),
    };
    let input = plan(vec![7, 8], vec![vec![7, 9]]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    let error =
        execute_prepared_default_construction(&mut prepared, &default, &bindings, &[], &mut scope)
            .expect_err("equal raw counts must not hide an undeclared assigned source key");
    assert!(matches!(
        error.kind,
        RuntimeInstantiationErrorKind::SourceBinding {
            error:
                crate::builder::context::ListConstructionKernelError::AssignedElementNotDeclared {
                    assigned_occurrence: 1,
                },
            ..
        }
    ));
    assert_eq!(prepared.bound_list_source_count(), 0);
}

#[test]
fn valid_fully_assigned_default_binds_once_and_skips_list_work() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let (mut prepared, mut phases, bindings) =
        CompiledRuntimePhaseRunner::try_new(executor(&SolverConfig::default()))
            .expect("structural preparation must not validate a source")
            .into_prepared_parts();
    let default = match phases.remove(0) {
        PreparedRuntimePhase::DefaultRuntime(default) => default,
        _ => panic!("omitted configuration must retain one unresolved default node"),
    };
    let input = plan(vec![7, 8], vec![vec![7, 8]]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    let execution =
        execute_prepared_default_construction(&mut prepared, &default, &bindings, &[], &mut scope)
            .expect("a valid complete source should bind and report no list-construction work");
    let list_stage = execution
        .stages
        .iter()
        .find(|stage| {
            stage.stage
                == crate::runtime::compiler::DefaultConstructionStage::Preconstruction(
                    DefaultPreconstructionStage::ListConstruction,
                )
        })
        .expect("default execution records the list-construction boundary");
    assert_eq!(
        list_stage.outcome,
        ResolvedConstructionExecutionOutcome::SkippedNoWork
    );
    assert_eq!(prepared.bound_list_source_count(), 1);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 4);
}

#[test]
fn staged_default_prepares_clarke_wright_from_the_structural_catalog() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let executor = executor(&SolverConfig::default());
    let (prepared, phases, bindings) = CompiledRuntimePhaseRunner::try_new(executor)
        .expect("default source registration is structural")
        .into_prepared_parts();
    let phase_index = match phases.as_slice() {
        [PreparedRuntimePhase::DefaultRuntime(default)] => default.phase_index,
        _ => panic!("omitted configuration must remain one unresolved default node"),
    };
    let input = plan(vec![1, 2, 3], vec![Vec::new()]);
    let staged = super::super::super::super::defaults::resolve_default_preconstruction_stage(
        &bindings,
        &[],
        DefaultPreconstructionStage::ListConstruction,
        &input,
    );
    let Ok([step]) = <[_; 1]>::try_from(staged.steps) else {
        panic!("savings-capable default must choose exactly one CW child");
    };

    with_default_construction(
        phase_index,
        step.kind,
        step.binding_index,
        &bindings,
        &[],
        |work| {
            let BorrowedConstruction::List(ListConstructionKind::ClarkeWright, [source]) = work
            else {
                panic!("expected one savings source")
            };
            assert_eq!(*source, PreparedListSlot::new(phase_index, 0));
        },
    );
    let after = plan(vec![1, 2, 3], vec![vec![1, 2, 3]]);
    let kopt = crate::runtime::compiler::defaults::resolve_default_postconstruction_kopt(
        &bindings, &after,
    );
    let [step] = kopt.steps.as_slice() else {
        panic!("expected a route with content")
    };
    with_default_construction(
        phase_index,
        step.kind,
        step.binding_index,
        &bindings,
        &[],
        |work| {
            let BorrowedConstruction::KOpt([slot]) = work else {
                panic!("expected one route")
            };
            assert!(std::ptr::eq(slot, &bindings.list_slots[0]));
        },
    );
    assert_eq!(prepared.bound_list_source_count(), 0);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 0);
}

#[test]
fn staged_default_executes_canonical_clarke_wright_at_the_reached_boundary() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    let executor = executor(&SolverConfig::default());
    let (mut prepared, mut phases, bindings) = CompiledRuntimePhaseRunner::try_new(executor)
        .expect("default source registration is structural")
        .into_prepared_parts();
    let default = match phases.remove(0) {
        PreparedRuntimePhase::DefaultRuntime(default) => default,
        _ => panic!("omitted configuration must retain one staged default node"),
    };
    let input = plan(vec![1, 2, 3], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);

    assert!(
        execute_prepared_default_construction(&mut prepared, &default, &bindings, &[], &mut scope)
            .expect("reached default CW binds and executes")
            .ran_child_phase
    );
    assert_eq!(scope.working_solution().routes.iter().flatten().count(), 3);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 3);
    assert_eq!(prepared.bound_list_source_count(), 1);
    let mut placed = assigned(scope.working_solution());
    placed.sort_unstable();
    assert_eq!(placed, [1, 2, 3]);
    scope.mutate(|director| {
        let plan = director.working_solution_mut();
        plan.elements = vec![7, 8];
        plan.routes[0].clear();
    });
    prepared.reset_list_source_bindings();
    assert_eq!(prepared.bound_list_source_count(), 0);
    let result =
        execute_prepared_default_construction(&mut prepared, &default, &bindings, &[], &mut scope)
            .expect("same default rebinds the changed source");
    assert!(result.ran_child_phase);
    assert_eq!(prepared.bound_list_source_count(), 1);
    assert_eq!(SOURCE_KEY_CALLS.load(Ordering::SeqCst), 5);
    let mut placed = assigned(scope.working_solution());
    placed.sort_unstable();
    assert_eq!(placed, [7, 8]);
}

#[derive(Debug)]
struct Marker;

impl CustomSearchPhase<Plan> for Marker {
    fn solve<D, ProgressCb>(&mut self, _: &mut SolverScope<'_, Plan, D, ProgressCb>)
    where
        D: solverforge_scoring::Director<Plan>,
        ProgressCb: ProgressCallback<Plan>,
    {
    }
}

fn build_marker(_: &SearchContext<Plan, usize, Meter, Meter>) -> Marker {
    EXTENSION_BUILD_CALLS.fetch_add(1, Ordering::SeqCst);
    Marker
}

#[test]
fn eager_extension_preparation_precedes_lazy_source_binding() {
    let _guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    EXTENSION_BUILD_CALLS.store(0, Ordering::SeqCst);
    let config = SolverConfig {
        phases: vec![
            PhaseConfig::Custom(CustomPhaseConfig {
                name: "marker".to_string(),
            }),
            construction(ConstructionHeuristicType::ListCheapestInsertion),
        ],
        ..SolverConfig::default()
    };
    let context = SearchContext::new(descriptor(), model(), config.resolved_random_seed())
        .expect("search context should bind");
    let input = RuntimeGraphInput::new(
        context,
        CustomPhaseNode::new(NoTypedExtensions, "marker", build_marker),
    );
    let graph = compile_runtime_graph(&config, input).expect("extension name is declared");
    let executor = CompiledRuntimeExecutor::new(graph);

    let (mut prepared, mut phases, bindings) = CompiledRuntimePhaseRunner::try_new(executor)
        .expect("source binding belongs to the reached construction boundary")
        .into_prepared_parts();
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 1);
    let construction = match phases.remove(1) {
        PreparedRuntimePhase::Construction(construction) => construction,
        _ => panic!("configured construction should remain after eager extension preparation"),
    };
    let input = plan(vec![9, 9], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);
    let error = execute_prepared_construction(
        &mut prepared,
        &construction,
        &bindings,
        &[],
        false,
        None,
        &mut scope,
    )
    .expect_err("the reached malformed source must fail at its own boundary");

    assert!(matches!(
        error.kind,
        RuntimeInstantiationErrorKind::SourceBinding { .. }
    ));
    assert_eq!(EXTENSION_BUILD_CALLS.load(Ordering::SeqCst), 1);
}

#[test]
fn optional_construction_keeps_its_share_of_a_time_limited_solve() {
    use crate::runtime::compiler::executor::default_construction::optional_construction_budget;

    let input = plan(vec![7], vec![Vec::new()]);
    let director = ScoreDirector::simple(input, descriptor(), |plan, _| entity_count(plan));
    let mut scope = SolverScope::new(director);
    assert!(
        optional_construction_budget(&scope).is_none(),
        "a solve without a time limit leaves the optional pass unbounded"
    );
    scope.set_time_limit(std::time::Duration::from_secs(60));
    assert_eq!(
        optional_construction_budget(&scope),
        Some(std::time::Duration::from_secs(12)),
        "a fifth of a 60 s solve"
    );
    scope.set_time_limit(std::time::Duration::from_secs(4));
    assert_eq!(
        optional_construction_budget(&scope),
        Some(std::time::Duration::from_millis(800)),
        "a fifth of a 4 s solve, not rounded to whole seconds"
    );
}

#[test]
fn optional_construction_in_a_partition_shares_the_inherited_deadline() {
    use crate::runtime::compiler::executor::default_construction::optional_construction_budget;

    let director =
        ScoreDirector::simple(plan(vec![7], vec![Vec::new()]), descriptor(), |plan, _| {
            entity_count(plan)
        });
    let mut parent = SolverScope::new(director);
    parent.set_time_limit(std::time::Duration::from_secs(60));
    parent.start_solving();
    let budget = parent.child_phase_budget();
    let child_director =
        ScoreDirector::simple(plan(vec![7], vec![Vec::new()]), descriptor(), |plan, _| {
            entity_count(plan)
        });
    let mut child = parent
        .child_config(Some(&budget))
        .build_scope(child_director, 7);
    child.start_solving();
    let share = optional_construction_budget(&child).expect("the partition inherits a deadline");
    assert!(
        share > std::time::Duration::from_millis(11_900)
            && share <= std::time::Duration::from_secs(12),
        "a fifth of the 60 s the partition inherits, less the time already spent: {share:?}"
    );
}

#[test]
fn filtered_scalar_stages_borrow_the_original_group_table_and_slot() {
    use crate::builder::context::scalar::group::bind_scalar_groups;
    use crate::builder::{ScalarVariableSlot, ValueSource};
    use crate::phase::construction::ScalarOrMixedSlotOrder;
    use crate::planning::{scalar::target::ScalarTarget, ScalarGroup};
    use crate::runtime::compiler::defaults::{
        compile_default_runtime_bindings, resolve_default_preconstruction_stage,
    };
    use DefaultPreconstructionStage::{AssignmentOptional, AssignmentRequired, ScalarFirstFit};

    // Each row is a prefix of assigned scalar values. The first group is complete.
    let slot = |index, name| {
        ScalarVariableSlot::new(
            0,
            index,
            "Vehicle",
            entity_count,
            name,
            |plan, row, col| plan.routes[row].get(col).copied(),
            |plan, row, col, value| {
                plan.routes[row].truncate(col);
                plan.routes[row].extend(value);
            },
            ValueSource::EntitySlice {
                values_for_entity: |plan, _, _| &plan.elements,
            },
            true,
        )
    };
    let slots = [slot(0, "first"), slot(1, "second"), slot(2, "other")];
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::assignment(
                "first_group",
                ScalarTarget::from_descriptor_index(0, "first"),
            )
            .with_required_entity(|_, _| false),
            ScalarGroup::candidates(
                "seed",
                vec![ScalarTarget::from_descriptor_index(0, "first")],
                |_, _| Vec::new(),
            ),
            ScalarGroup::assignment(
                "second_group",
                ScalarTarget::from_descriptor_index(0, "second"),
            )
            .with_required_entity(|_, row| row == 0),
        ],
        &slots,
    );
    let original = std::ptr::from_ref(&groups[2]);
    let model: Model = RuntimeModel::new(slots.into_iter().map(VariableSlot::Scalar).collect())
        .with_scalar_groups(groups);
    let descriptor = SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Vehicle", TypeId::of::<Vec<usize>>(), "routes").with_variable(
            VariableDescriptor::genuine("first").with_usize_accessors(
                |entity| {
                    entity
                        .downcast_ref::<Vec<usize>>()
                        .unwrap()
                        .first()
                        .copied()
                },
                |entity, value| {
                    let row = entity.downcast_mut::<Vec<usize>>().unwrap();
                    row.clear();
                    row.extend(value);
                },
            ),
        ),
    );
    let bindings = compile_default_runtime_bindings(&descriptor, &model, false, None).unwrap();
    assert_eq!(bindings.assignment_groups, [0, 2]);
    let both = resolve_default_preconstruction_stage(
        &bindings,
        model.scalar_groups(),
        AssignmentOptional,
        &plan(vec![0, 1], vec![vec![0, 1], vec![]]),
    );
    assert!(both.steps.iter().map(|step| step.binding_index).eq([0, 2]));
    assert!(!bindings.group_scalar_bindings.is_empty());
    let mut input = plan(vec![0, 1], vec![vec![0], vec![1]]);
    assert!(resolve_default_preconstruction_stage(
        &bindings,
        model.scalar_groups(),
        AssignmentOptional,
        &input
    )
    .steps
    .is_empty());
    for stage in [AssignmentRequired, AssignmentOptional, ScalarFirstFit] {
        if stage == AssignmentOptional {
            input.routes[0].push(1);
        }
        let plan =
            resolve_default_preconstruction_stage(&bindings, model.scalar_groups(), stage, &input);
        let [step] = plan.steps.as_slice() else {
            panic!("expected one child at {stage:?}")
        };
        assert_eq!(step.required_only, stage == AssignmentRequired);
        with_default_construction(
            0,
            step.kind,
            step.binding_index,
            &bindings,
            model.scalar_groups(),
            |work| match work {
                BorrowedConstruction::GroupedScalar {
                    group_index,
                    group,
                    scalar_bindings,
                } => {
                    assert_ne!(stage, ScalarFirstFit);
                    assert_eq!(group_index, 2);
                    assert!(std::ptr::eq(group, original));
                    assert!(std::ptr::eq(
                        scalar_bindings,
                        bindings.group_scalar_bindings.as_slice()
                    ));
                }
                BorrowedConstruction::ScalarOrMixed {
                    scalar_slots: [slot],
                    slot_order:
                        [ScalarOrMixedSlotOrder::Scalar {
                            scalar_index: 0,
                            construction_slot_index: 2,
                        }],
                    ..
                } => {
                    assert_eq!(stage, ScalarFirstFit);
                    assert!(std::ptr::eq(slot, &bindings.scalar_slots[2].slot));
                }
                _ => panic!("unexpected default work at {stage:?}"),
            },
        );
    }
}
