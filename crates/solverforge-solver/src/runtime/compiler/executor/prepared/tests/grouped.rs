use super::*;
use crate::builder::context::scalar::group::bind_scalar_groups;
use crate::builder::{ScalarVariableSlot, ValueSource};
use crate::planning::{scalar::target::ScalarTarget, ScalarCandidate, ScalarGroup};
use crate::runtime::compiler::executor::execute::BorrowedConstruction;
use solverforge_core::domain::{EntityCollectionExtractor, ValueRangeType};

fn scalar_descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Vehicle", TypeId::of::<Vec<usize>>(), "routes")
            .with_logical_id(EntityClassId(0))
            .with_extractor(Box::new(EntityCollectionExtractor::new(
                "Vehicle",
                "routes",
                |p: &Plan| &p.routes,
                |p: &mut Plan| &mut p.routes,
            )))
            .with_variable(
                VariableDescriptor::genuine("first")
                    .with_logical_id(VariableId(0))
                    .with_allows_unassigned(true)
                    .with_value_range_type(ValueRangeType::EntityDependent)
                    .with_usize_accessors(
                        |row| row.downcast_ref::<Vec<usize>>().unwrap().first().copied(),
                        |row, value| {
                            let row = row.downcast_mut::<Vec<usize>>().unwrap();
                            row.clear();
                            row.extend(value);
                        },
                    ),
            ),
    )
}

fn target() -> ScalarTarget<Plan> {
    ScalarTarget::from_descriptor_index(0, "first")
}

fn assignment_slot() -> ScalarVariableSlot<Plan> {
    ScalarVariableSlot::new(
        0,
        0,
        "Vehicle",
        entity_count,
        "first",
        |p, row, _| p.routes[row].first().copied(),
        |p, row, _, value| {
            p.routes[row].clear();
            p.routes[row].extend(value);
        },
        ValueSource::EntitySlice {
            values_for_entity: |p, _, _| &p.elements,
        },
        true,
    )
}

#[test]
fn resolved_construction_ordering_follows_required_dispatch() {
    use crate::phase::Phase;
    use solverforge_config::SearchPolicy::{Adaptive, Static};

    for (policy, explicit, ordering, reason) in [
        (None, false, "static", "not_qualified"),
        (Some(Static), false, "static", "solver_request"),
        (Some(Adaptive), false, "live_support", "solver_request"),
        (Some(Adaptive), true, "static", "explicit_construction"),
        (None, true, "static", "phase_only"),
    ] {
        let slot = assignment_slot();
        let groups = bind_scalar_groups(
            vec![ScalarGroup::assignment("fill", target()).with_required_entity(|_, _| true)],
            &[slot],
        );
        let model: Model =
            RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
        let mut config = SolverConfig {
            search_policy: policy,
            random_seed: Some(11),
            termination: Some(TerminationConfig {
                step_count_limit: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        if explicit {
            config.phases.push(PhaseConfig::ConstructionHeuristic(
                ConstructionHeuristicConfig {
                    construction_heuristic_type: ConstructionHeuristicType::FirstFit,
                    group_name: Some("fill".into()),
                    construction_obligation:
                        solverforge_config::ConstructionObligation::AssignWhenCandidateExists,
                    ..Default::default()
                },
            ));
            config.phases.push(PhaseConfig::LocalSearch(
                solverforge_config::LocalSearchConfig {
                    search_policy: policy.is_none().then_some(Adaptive),
                    ..Default::default()
                },
            ));
        }
        let context =
            SearchContext::new(scalar_descriptor(), model, config.resolved_random_seed()).unwrap();
        let graph =
            compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
                .unwrap();
        let mut runner =
            CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
        let director = ScoreDirector::simple(
            plan(vec![0, 1], vec![vec![], vec![]]),
            scalar_descriptor(),
            |p, _| entity_count(p),
        );
        let mut scope = SolverScope::new(director);
        scope.inphase_step_count_limit = Some(2);
        scope.start_solving();
        runner.solve(&mut scope);
        runner.on_solver_terminal(&mut scope);
        assert!(scope
            .working_solution()
            .routes
            .iter()
            .all(|row| row.len() == 1));
        let terminal = scope.stats().snapshot().resolved_phase_plan.unwrap();
        let construction = &terminal.children[0].children[0];
        let step = if explicit {
            construction
        } else {
            construction
                .children
                .iter()
                .flat_map(|stage| &stage.children)
                .find(|step| {
                    step.attributes
                        .iter()
                        .any(|a| a.key == "kind" && a.value == "assignment_required")
                })
                .unwrap()
        };
        let attribute = |key: &str| {
            step.attributes
                .iter()
                .find(|a| a.key == key)
                .unwrap()
                .value
                .as_str()
        };
        assert_eq!(attribute("construction_ordering"), ordering);
        assert_eq!(attribute("construction_ordering_reason"), reason);
    }
}

#[test]
fn named_group_phases_reuse_model_groups_and_one_resolved_table() {
    let slot = assignment_slot();
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::candidates("seed", vec![target()], |_, _| {
                vec![ScalarCandidate::new("seed", vec![target().set(0, Some(1))])]
            }),
            ScalarGroup::assignment("fill", target()).with_required_entity(|_, _| true),
        ],
        &[slot],
    );
    let original = groups.as_ptr();
    let assignment = std::ptr::from_ref(&groups[1]);
    let model: Model =
        RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);
    let fixture = || SolverConfig {
        phases: ["seed", "fill", "seed", "fill"]
            .into_iter()
            .map(|name| {
                PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig {
                    construction_heuristic_type: ConstructionHeuristicType::FirstFit,
                    group_name: Some(name.into()),
                    construction_obligation:
                        solverforge_config::ConstructionObligation::AssignWhenCandidateExists,
                    ..Default::default()
                })
            })
            .collect(),
        ..Default::default()
    };
    let config = fixture();
    let context =
        SearchContext::new(scalar_descriptor(), model, config.resolved_random_seed()).unwrap();
    let input = RuntimeGraphInput::new(context, NoDynamicExtensions);
    let names: Vec<_> = config
        .phases
        .iter()
        .map(|phase| {
            let PhaseConfig::ConstructionHeuristic(config) = phase else {
                panic!()
            };
            config.group_name.as_ref().unwrap().as_ptr()
        })
        .collect();
    let graph = compile_runtime_graph(config, &input).unwrap();
    let table = graph.default_bindings().group_scalar_bindings.as_slice();
    assert_eq!(table.len(), 1);
    let table = std::ptr::from_ref(table);
    let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let (_, phases, bindings, _) = runner.into_prepared_parts();
    let groups = input.context().model().scalar_groups();
    assert_eq!(groups.as_ptr(), original);
    assert_eq!(bindings.assignment_groups, [1]);
    assert_eq!(phases.len(), 4);
    for ((phase, expected), name) in phases.iter().zip([0, 1, 0, 1]).zip(names) {
        let PreparedRuntimePhase::Construction(construction) = phase else {
            panic!()
        };
        let (
            prepared_config,
            BorrowedConstruction::GroupedScalar {
                group_index,
                group,
                scalar_bindings,
            },
        ) = construction.borrow_work(&bindings, groups)
        else {
            panic!()
        };
        assert_eq!(prepared_config.group_name.as_ref().unwrap().as_ptr(), name);
        assert_eq!(group_index, expected);
        assert!(std::ptr::eq(group, &groups[expected]));
        assert!(std::ptr::eq(scalar_bindings, table));
    }
    use crate::runtime::compiler::{graph::CompiledSelectorNode, selector_tree::compile_selector};
    use solverforge_config::{GroupedScalarMoveSelectorConfig, MoveSelectorConfig, SelectionOrder};
    let selector = compile_selector(
        &MoveSelectorConfig::GroupedScalarMoveSelector(GroupedScalarMoveSelectorConfig {
            group_name: "fill".into(),
            selection_order: None,
            selection_metric: None,
            value_candidate_limit: None,
            max_moves_per_step: None,
            require_hard_improvement: false,
        }),
        SelectionOrder::Original,
        "fill",
        &scalar_descriptor(),
        input.context().model(),
    )
    .unwrap();
    let (mut nodes, root) = selector.into_parts();
    let Some(CompiledSelectorNode::GroupedScalar { selector, .. }) = nodes[root.index()].take()
    else {
        panic!()
    };
    let graph = compile_runtime_graph(fixture(), input).unwrap();
    let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let crate::runtime::compiler::input::RunnerSource::Providers(storage) =
        runner.source_for_test()
    else {
        panic!("named construction should release its input")
    };
    assert_eq!(storage.scalar_groups.as_ptr(), original);
    let director = ScoreDirector::simple(
        plan(vec![0, 1], vec![vec![], vec![]]),
        scalar_descriptor(),
        |p, _| entity_count(p),
    );
    {
        use crate::heuristic::selector::move_selector::MoveCursor;
        assert_eq!(selector.size(&storage.scalar_groups, &director), 256);
        let larger = ScoreDirector::simple(
            plan(vec![0, 1], vec![vec![]; 100]),
            scalar_descriptor(),
            |p, _| entity_count(p),
        );
        assert_eq!(selector.size(&storage.scalar_groups, &larger), 400);
        let mut cursor = selector.open_group(
            &storage.scalar_groups,
            &mut None,
            &director,
            Default::default(),
        );
        assert!(std::ptr::eq(cursor.group_for_test(), assignment));
        let id = cursor.next_candidate(director.working_solution()).unwrap();
        let winner = cursor.take_candidate(id);
        assert!(!winner.edits().is_empty());
        assert!(std::ptr::eq(cursor.group_for_test(), assignment));
    }
    let result = Solver::new(runner).solve(director, Some(&fixture()));
    assert_eq!(result.solution.routes, [vec![1], vec![0]]);
}
