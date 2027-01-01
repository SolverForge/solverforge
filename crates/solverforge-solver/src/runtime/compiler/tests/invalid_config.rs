use super::*;

#[test]
fn invalid_acceptor_and_forager_values_fail_compilation_with_the_key_path() {
    let cases = [
        (
            Some(AcceptorConfig::TabuSearch(TabuSearchConfig {
                entity_tabu_size: Some(0),
                ..TabuSearchConfig::default()
            })),
            None,
            "phases[1].local_search.acceptor.entity_tabu_size",
        ),
        (
            Some(AcceptorConfig::SimulatedAnnealing(
                SimulatedAnnealingConfig {
                    decay_rate: Some(0.0),
                    ..SimulatedAnnealingConfig::default()
                },
            )),
            None,
            "phases[1].local_search.acceptor.decay_rate",
        ),
        (
            Some(AcceptorConfig::SimulatedAnnealing(
                SimulatedAnnealingConfig {
                    level_temperatures: Some(vec![1.0, 2.0]),
                    ..SimulatedAnnealingConfig::default()
                },
            )),
            None,
            "phases[1].local_search.acceptor.level_temperatures",
        ),
        (
            Some(AcceptorConfig::LateAcceptance(LateAcceptanceConfig {
                late_acceptance_size: Some(0),
            })),
            None,
            "phases[1].local_search.acceptor.late_acceptance_size",
        ),
        (
            None,
            Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
                limit: Some(0),
            })),
            "phases[1].local_search.forager.limit",
        ),
    ];
    for (acceptor, forager, path) in cases {
        let error = match compile_policy(acceptor, forager) {
            Ok(_) => panic!("{path}: invalid value must fail compilation"),
            Err(error) => error,
        };
        assert_eq!(error.path, path);
        assert!(
            matches!(error.kind, RuntimeCompileErrorKind::InvalidValue { .. }),
            "{path}: {error}"
        );
    }
    compile_policy(
        Some(AcceptorConfig::TabuSearch(TabuSearchConfig {
            entity_tabu_size: Some(3),
            ..TabuSearchConfig::default()
        })),
        Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
            limit: Some(2),
        })),
    )
    .expect("valid acceptor and forager values compile");
}

#[test]
fn partitioned_search_cannot_rely_on_a_solve_score_to_stop_child_search() {
    use super::super::score_limits::validate_best_score_limits;
    use solverforge_core::score::HardSoftScore;

    let check = |solve: &str, phase: &str, child: &str| {
        let config = SolverConfig::from_toml_str(&format!(
            r#"[termination]
best_score_limit = "0hard/-16soft"
{solve}
[[phases]]
type = "partitioned_search"
partitioner = "by_task"
{phase}
[[phases.child_phases]]
type = "partitioned_search"
partitioner = "by_task"
[[phases.child_phases.child_phases]]
type = "local_search"
{child}
"#
        ))
        .unwrap();
        validate_best_score_limits::<HardSoftScore>(&config)
    };
    let error = check("", "", "termination = {}").unwrap_err();
    assert_eq!(
        error.path,
        "phases[0].partitioned_search.child_phases[0].partitioned_search.child_phases[0].local_search.termination"
    );
    check("minutes_spent_limit = 1", "", "").unwrap();
    check("", "termination = { step_count_limit = 12 }", "").unwrap();
    check("", "", "termination = { unimproved_step_count_limit = 3 }").unwrap();
    check("", "", r#"acceptor = { type = "hill_climbing" }"#).unwrap();
}

#[test]
fn unparsable_best_score_limits_fail_compilation_with_the_key_path() {
    use super::super::score_limits::validate_best_score_limits;
    use solverforge_config::{
        ConstructionHeuristicConfig, LocalSearchConfig, PartitionedSearchConfig, PhaseConfig,
        TerminationConfig,
    };
    use solverforge_core::score::HardSoftScore;

    let limit = |score: &str| {
        Some(TerminationConfig {
            best_score_limit: Some(score.to_string()),
            ..TerminationConfig::default()
        })
    };
    let partitioned = |child_limit: &str| {
        PhaseConfig::PartitionedSearch(PartitionedSearchConfig {
            child_phases: vec![
                PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig::default()),
                PhaseConfig::LocalSearch(LocalSearchConfig {
                    termination: limit(child_limit),
                    ..LocalSearchConfig::default()
                }),
            ],
            ..PartitionedSearchConfig::default()
        })
    };
    let cases = [
        (
            SolverConfig {
                termination: limit("0hard/-5sotf"),
                ..SolverConfig::default()
            },
            "termination.best_score_limit",
        ),
        (
            SolverConfig {
                phases: vec![PhaseConfig::ConstructionHeuristic(
                    ConstructionHeuristicConfig {
                        termination: limit("-1"),
                        ..ConstructionHeuristicConfig::default()
                    },
                )],
                ..SolverConfig::default()
            },
            "phases[0].construction.termination.best_score_limit",
        ),
        (
            SolverConfig {
                phases: vec![
                    PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig::default()),
                    partitioned("0hard"),
                ],
                ..SolverConfig::default()
            },
            "phases[1].partitioned_search.child_phases[1].local_search.termination.best_score_limit",
        ),
    ];
    for (config, path) in cases {
        let error = validate_best_score_limits::<HardSoftScore>(&config).expect_err(path);
        assert_eq!(error.path, path);
        assert!(
            matches!(error.kind, RuntimeCompileErrorKind::InvalidValue { .. }),
            "{path}: {error}"
        );
    }
    let valid = SolverConfig {
        termination: limit("0hard/-5soft"),
        phases: vec![partitioned("-1hard/0soft")],
        ..SolverConfig::default()
    };
    validate_best_score_limits::<HardSoftScore>(&valid).expect("valid limits compile");
}

fn fixed_union(weights: Vec<u64>) -> MoveSelectorConfig {
    use solverforge_config::{UnionMoveSelectorConfig, UnionSelectionOrder, UnionWeighting};
    MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        selection_order: Some(UnionSelectionOrder::StratifiedRandom),
        weighting: Some(UnionWeighting::Fixed),
        weights,
        selectors: vec![
            MoveSelectorConfig::ListChangeMoveSelector(ListChangeMoveConfig::default()),
            MoveSelectorConfig::ListRuinMoveSelector(ListRuinMoveSelectorConfig::default()),
        ],
    })
}

#[test]
fn a_zero_fixed_union_weight_disables_its_child() {
    compile(PrecedenceShape::Absent, fixed_union(vec![1, 0]))
        .expect("a zero weight disables the child instead of failing");
}

#[test]
fn candidate_count_stays_static_and_only_live_nested_choices_enable_adaptation() {
    use solverforge_config::{SearchPolicy, UnionMoveSelectorConfig, UnionWeighting};

    let compile_count = |solver, phase, second_weight| {
        let selector = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
            weighting: Some(UnionWeighting::CandidateCount),
            selectors: vec![
                MoveSelectorConfig::ListChangeMoveSelector(ListChangeMoveConfig::default()),
                fixed_union(vec![1, second_weight]),
            ],
            ..Default::default()
        });
        let config = SolverConfig {
            search_policy: solver,
            phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
                search_policy: phase,
                move_selector: Some(selector),
                ..Default::default()
            })],
            ..Default::default()
        };
        let context = SearchContext::new(
            descriptor(),
            model(PrecedenceShape::Absent),
            config.resolved_random_seed(),
        )
        .unwrap();
        compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
    };
    let adaptive = Some(SearchPolicy::Adaptive);
    compile_count(None, None, 0).expect("static candidate counts remain legal");
    for (solver, phase, path) in [
        (adaptive, None, "search_policy"),
        (None, adaptive, "phases[0].search_policy"),
    ] {
        let error = compile_count(solver, phase, 0).expect_err("no effective choice");
        assert_eq!(error.path, path);
        assert!(matches!(
            error.kind,
            RuntimeCompileErrorKind::LocalSearchShape { message } if message.contains("static")
        ));

        let graph = compile_count(solver, phase, 1).unwrap();
        let CompiledRuntimePhase::LocalSearch(CompiledLocalSearch::AcceptorForager {
            resolved_policy,
            selector: CompiledAcceptorForagerSelector::Explicit(selector),
        }) = &graph.phases[0]
        else {
            panic!("expected a compiled union")
        };
        assert_eq!(*resolved_policy, adaptive);
        assert_eq!(
            selector.eligibility_facts().report(),
            "root=candidate_count;root[1]=eligible"
        );
    }
}

#[test]
fn ordered_descent_cannot_adapt_even_with_an_eligible_union_neighborhood() {
    use solverforge_config::{LocalSearchType, SearchPolicy};

    let adaptive = Some(SearchPolicy::Adaptive);
    let compile = |request, sibling| {
        let mut phases = vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            search_policy: request,
            local_search_type: LocalSearchType::VariableNeighborhoodDescent,
            neighborhoods: vec![fixed_union(vec![1, 1])],
            ..Default::default()
        })];
        if sibling {
            phases.push(PhaseConfig::LocalSearch(LocalSearchConfig {
                move_selector: Some(fixed_union(vec![1, 1])),
                ..Default::default()
            }));
        }
        let config = SolverConfig {
            search_policy: adaptive,
            phases,
            ..Default::default()
        };
        let context = SearchContext::new(
            descriptor(),
            model(PrecedenceShape::Absent),
            config.resolved_random_seed(),
        )
        .unwrap();
        compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
    };
    for (request, sibling, path) in [
        (adaptive, true, "phases[0].search_policy"),
        (None, false, "search_policy"),
    ] {
        let error = compile(request, sibling).expect_err("descent is ordered");
        assert_eq!(error.path, path);
        assert!(matches!(
            error.kind,
            RuntimeCompileErrorKind::LocalSearchShape { message } if message.contains("static")
        ));
    }

    let graph = compile(None, true).unwrap();
    assert!(matches!(
        &graph.phases[0],
        CompiledRuntimePhase::LocalSearch(CompiledLocalSearch::VariableNeighborhoodDescent { .. })
    ));
    assert!(matches!(
        &graph.phases[1],
        CompiledRuntimePhase::LocalSearch(CompiledLocalSearch::AcceptorForager {
            resolved_policy: Some(SearchPolicy::Adaptive),
            ..
        })
    ));
}

#[test]
fn fixed_union_weights_that_are_all_zero_are_rejected() {
    let error = compile(PrecedenceShape::Absent, fixed_union(vec![0, 0]))
        .expect_err("a union without a live child is rejected");
    assert!(
        error.to_string().contains("at least one positive weight"),
        "{error}"
    );
}

#[test]
fn borrowed_fixed_union_compiles_wide_draw_intervals_without_consuming_the_declaration() {
    use crate::runtime::compiler::{graph::CompiledSelectorNode, selector_tree::compile_selector};
    let weights = vec![u64::MAX, 7];
    let original = weights.as_ptr();
    let selector = fixed_union(weights);
    let model = model(PrecedenceShape::Absent);
    for _ in 0..2 {
        let graph = compile_selector(
            &selector,
            solverforge_config::SelectionOrder::Original,
            "selector",
            &descriptor(),
            &model,
        )
        .unwrap();
        let (mut nodes, root) = graph.into_parts();
        let Some(CompiledSelectorNode::Union { weights, .. }) = nodes[root.index()].take() else {
            panic!("expected a fixed union")
        };
        let first = u128::from(u64::MAX);
        assert_eq!(weights.intervals(), &[first, first + 7]);
        let MoveSelectorConfig::UnionMoveSelector(config) = &selector else {
            unreachable!()
        };
        assert_eq!(config.weights.as_ptr(), original);
        assert_eq!(config.weights, [u64::MAX, 7]);
    }
}
