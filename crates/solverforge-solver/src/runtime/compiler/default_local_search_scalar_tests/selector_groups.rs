use super::*;

#[test]
fn trace_omitted_selector_provenance_keeps_the_explicit_local_search_policy() {
    let local_search = LocalSearchConfig {
        local_search_type: LocalSearchType::AcceptorForager,
        acceptor: Some(AcceptorConfig::HillClimbing {}),
        forager: Some(ForagerConfig::FirstAccepted {}),
        termination: Some(TerminationConfig {
            step_count_limit: Some(17),
            ..TerminationConfig::default()
        }),
        ..LocalSearchConfig::default()
    };
    let expected_config = format!("{local_search:?}");
    let config = SolverConfig {
        phases: vec![PhaseConfig::LocalSearch(local_search)],
        ..SolverConfig::default()
    };
    let context = SearchContext::new(
        descriptor(),
        dynamic_scalar_model(),
        config.resolved_random_seed(),
    )
    .expect("search context should bind");
    let graph = compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
        .expect("explicit policy with an omitted selector compiles");
    let expected_selector_count = graph
        .default_bindings()
        .local_search_plan
        .as_ref()
        .expect("the omitted selector has a default declaration")
        .selectors
        .len();
    let executor = super::super::executor::CompiledRuntimeExecutor::new(graph);
    let mut runner = super::super::executor::CompiledRuntimePhaseRunner::try_new(executor)
        .expect("the explicit phase lowers against the default selector tree");
    let phase = runner.take_phase_plan_for_test(0);
    let declaration = &phase.children[0];

    assert_eq!(
        declaration.kind,
        "solverforge.runtime.local_search.acceptor_forager"
    );
    assert_eq!(
        phase_trace_value(declaration, "acceptor").as_deref(),
        Some("configured:HillClimbing")
    );
    assert_eq!(
        phase_trace_value(declaration, "forager").as_deref(),
        Some("configured:FirstAccepted")
    );
    assert_eq!(
        phase_trace_value(declaration, "config"),
        Some(expected_config)
    );
    assert_eq!(declaration.children.len(), expected_selector_count);
    assert!(declaration
        .children
        .iter()
        .all(|child| { child.kind == "solverforge.runtime.default_local_search.selector" }));
}

#[test]
fn typed_and_dynamic_assignment_groups_hide_scalar_leaves_and_keep_group_policy() {
    for plan in [
        default_plan(static_assignment_model()),
        default_plan(dynamic_assignment_model()),
    ] {
        assert_eq!(
            signature(&plan),
            vec![(
                DefaultLocalSearchSelectorFamily::GroupedScalar,
                DefaultSelectorCapabilityPolicy::DeclaredCapabilities,
            )],
        );
        assert_eq!(
            plan.components.acceptor,
            DefaultLocalSearchAcceptorPolicy::DiversifiedLateAcceptance { history_size: 400 }
        );
        assert_eq!(
            plan.components.forager,
            DefaultLocalSearchForagerPolicy::AcceptedCount { limit: 32 }
        );
        assert!(plan.candidate_trace_plan().is_complete());
    }
}

#[test]
fn assignment_and_candidate_groups_reject_sharing_one_name() {
    let slot = scalar_slot();
    let groups = bind_scalar_groups(
        vec![
            ScalarGroup::candidates(
                "worker_assignment",
                vec![ScalarTarget::from_descriptor_index(0, "worker")],
                |_, limits| {
                    vec![crate::planning::ScalarCandidate::new(
                        "duplicate_probe",
                        vec![ScalarTarget::from_descriptor_index(0, "worker").set(0, Some(1))],
                    )]
                    .into_iter()
                    .take(limits.value_candidate_limit.unwrap_or(usize::MAX))
                    .collect()
                },
            ),
            ScalarGroup::assignment(
                "worker_assignment",
                ScalarTarget::from_descriptor_index(0, "worker"),
            ),
        ],
        &[scalar_slot()],
    );
    let model: Model =
        RuntimeModel::new(vec![VariableSlot::Scalar(slot)]).with_scalar_groups(groups);

    let error = match SearchContext::new(descriptor(), model, None) {
        Err(error) => error,
        Ok(_) => panic!("assignment and callback provider must not share one group name"),
    };
    let message = match error {
        crate::RuntimeBuildError::Declaration { message } => message,
        other => panic!("expected a declaration error, got: {other}"),
    };
    assert!(
        message.contains("scalar group `worker_assignment` is registered more than once"),
        "duplicate group names must be rejected at model resolution: {message}"
    );
}

#[test]
fn trace_inherited_default_policy_requires_a_reachable_choice_in_this_partition() {
    let config = SolverConfig {
        search_policy: Some(solverforge_config::SearchPolicy::Adaptive),
        termination: Some(TerminationConfig {
            step_count_limit: Some(12),
            ..Default::default()
        }),
        ..Default::default()
    };
    for (model, expected, report) in [
        (dynamic_scalar_model(), "static", "root=enabled_count"),
        (
            dynamic_assignment_model(),
            "adaptive",
            "root=enabled_count;root[0]=eligible",
        ),
    ] {
        let context =
            SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
        let mut found = true; // An eligible sibling already consumed the request.
        let mut graph = super::super::compile::compile_subgraph(
            config.clone(),
            RuntimeGraphInput::new(context, NoDynamicExtensions),
            &mut found,
        )
        .unwrap();
        // Isolate one declared family: only the assignment has an inner decision.
        let bindings = &mut graph.default_bindings;
        let plan = bindings.local_search_plan.as_mut().unwrap();
        plan.selectors.truncate(1);
        plan.selection_order = solverforge_config::UnionSelectionOrder::Sequential;
        bindings.local_search_nodes.truncate(1);
        let executor = super::super::executor::CompiledRuntimeExecutor::new(graph);
        let mut runner =
            super::super::executor::CompiledRuntimePhaseRunner::try_new(executor).unwrap();
        let phase = runner.take_phase_plan_for_test(0);
        let search = &phase.children[0];
        assert_eq!(
            phase_trace_value(search, "selector_eligibility").as_deref(),
            Some(report)
        );
        assert_eq!(
            phase_trace_value(search, "search_policy").as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn trace_explicit_selector_preserves_nested_paths_and_disabled_siblings() {
    use solverforge_config::{
        LimitedNeighborhoodConfig, MoveSelectorConfig as Selector, UnionMoveSelectorConfig,
        UnionWeighting,
    };
    let leaf = || Selector::ChangeMoveSelector(Default::default());
    let nested = Selector::LimitedNeighborhood(LimitedNeighborhoodConfig {
        selected_count_limit: 2,
        selector: Box::new(Selector::UnionMoveSelector(UnionMoveSelectorConfig {
            selectors: vec![leaf(), leaf()],
            ..Default::default()
        })),
    });
    let local = LocalSearchConfig {
        move_selector: Some(Selector::UnionMoveSelector(UnionMoveSelectorConfig {
            weighting: Some(UnionWeighting::Fixed),
            weights: vec![1, 1, 0],
            selectors: vec![leaf(), nested, leaf()],
            ..Default::default()
        })),
        ..Default::default()
    };
    let signature = format!("{local:?}");
    let config = SolverConfig {
        phases: vec![PhaseConfig::LocalSearch(local)],
        ..Default::default()
    };
    let context = SearchContext::new(
        descriptor(),
        dynamic_scalar_model(),
        config.resolved_random_seed(),
    )
    .unwrap();
    let graph = compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
        .unwrap();
    let executor = super::super::executor::CompiledRuntimeExecutor::new(graph);
    let mut runner = super::super::executor::CompiledRuntimePhaseRunner::try_new(executor).unwrap();
    let phase = runner.take_phase_plan_for_test(0);
    let search = &phase.children[0];
    assert_eq!(phase_trace_value(search, "config"), Some(signature));
    assert_eq!(
        phase_trace_value(search, "selector_eligibility").as_deref(),
        Some("root=eligible;root[1].selector=eligible;root[2]=zero_weight")
    );
}
