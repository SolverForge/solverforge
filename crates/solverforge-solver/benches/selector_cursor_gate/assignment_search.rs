// The fixture's flat score keeps the constructed roster on a feasible plateau.
// Dry windows then move the adaptive scheduler into interval-prefix search.
const ASSIGNMENT_SEARCH_STEPS: u64 = 96;

fn assignment_search_runner() -> Runner {
    use solverforge_config::{
        AcceptedCountForagerConfig, AcceptorConfig, ConstructionObligation, ForagerConfig,
        MoveThreadCount, SearchPolicy, TerminationConfig,
    };
    let mut config = assignment_config();
    config.move_thread_count = MoveThreadCount::None;
    config.phases = vec![
        PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig {
            construction_heuristic_type: ConstructionHeuristicType::FirstFit,
            construction_obligation: ConstructionObligation::AssignWhenCandidateExists,
            group_name: Some("shift_assignment".into()),
            ..Default::default()
        }),
        PhaseConfig::LocalSearch(LocalSearchConfig {
            search_policy: Some(SearchPolicy::Adaptive),
            // Only the omitted selector enables adaptive escape on the grouped leaf.
            move_selector: None,
            acceptor: Some(AcceptorConfig::LateAcceptance(Default::default())),
            forager: Some(ForagerConfig::AcceptedCount(AcceptedCountForagerConfig {
                limit: Some(8),
            })),
            termination: Some(TerminationConfig {
                step_count_limit: Some(ASSIGNMENT_SEARCH_STEPS),
                ..Default::default()
            }),
            ..Default::default()
        }),
    ];
    Runner::compile(&mut config, assignment_context()).expect("adaptive assignment must compile")
}

fn assignment_search_result(runner: &mut Runner, check_work: bool) -> (usize, u64) {
    let director = plan_director(unassigned_plan(ASSIGNMENT_ROWS), &assignment_variables());
    let mut scope = SolverScope::new(director).with_seed(SEED);
    scope.start_solving();
    runner.solve(&mut scope);
    let stats = scope.stats();
    if check_work {
        // Keep the telemetry snapshot outside the measured iterations.
        let report = stats.snapshot();
        let [construction, search] = report.phases.as_slice() else {
            panic!("expected required construction followed by local search");
        };
        assert!(construction.moves_applied > 0);
        assert_eq!(report.scalar_assignment_required_remaining, 0);
        assert_eq!(search.moves_applied, ASSIGNMENT_SEARCH_STEPS);
        assert!(search.moves_evaluated >= ASSIGNMENT_SEARCH_STEPS * 8);
        assert!(report.move_telemetry.iter().any(|kind| {
            kind.move_label == "scalar_assignment_value_long_window_swap"
                && kind.moves_evaluated > 0
        }));
        // Even allowing a phase-entry score and one replay per commit, ordinary
        // single-endpoint trials cannot account for this many calculations.
        assert!(search.score_calculations > search.moves_evaluated + search.moves_applied + 1);
    }
    let mut hash = FNV_OFFSET;
    mix_u64(&mut hash, stats.moves_generated());
    mix_u64(&mut hash, stats.moves_accepted());
    mix_u64(&mut hash, stats.moves_applied());
    mix_u64(&mut hash, stats.score_calculations());
    for plan in [
        scope.working_solution(),
        scope.best_solution().expect("missing incumbent"),
    ] {
        for shift in &plan.vehicles {
            let [nurse] = shift.visits.as_slice() else {
                panic!("every required shift must have one nurse");
            };
            mix(&mut hash, *nurse);
        }
    }
    (stats.moves_evaluated() as usize, hash)
}

fn assignment_adaptive() {
    let expected = assignment_search_result(&mut assignment_search_runner(), true);
    let mut runners = (0..iterations())
        .map(|_| assignment_search_runner())
        .collect::<Vec<_>>();
    emit("assignment_adaptive", expected.0, || {
        let mut count = 0;
        let mut hash = FNV_OFFSET;
        for runner in &mut runners {
            let result = assignment_search_result(runner, false);
            assert_eq!(result, expected);
            count += result.0;
            mix_u64(&mut hash, result.1);
        }
        (count, hash, hash)
    });
}

// A bare phase runner only observes phase-local limits. Exercise solver-wide
// termination and default required construction through the configured session.
#[cfg(test)]
mod assignment_session {
    use super::*;
    use solverforge_solver::{SolverEvent, SolverManager};

    const ROWS: usize = 4 * ASSIGNMENT_SHIFTS_PER_DAY;
    const LIMIT: u64 = ROWS as u64 + ASSIGNMENT_SEARCH_STEPS;

    impl solverforge_solver::Solvable for Plan {
        fn solve(
            self,
            runtime: solverforge_solver::SolverRuntime<Self>,
            provenance: Option<solverforge_solver::QualifiedCandidateTraceRunProvenance>,
        ) -> solverforge_solver::RuntimeBuildResult<()> {
            let mut config = assignment_config();
            assert!(config.phases.is_empty());
            config.move_thread_count = solverforge_config::MoveThreadCount::None;
            config.search_policy = Some(solverforge_config::SearchPolicy::Adaptive);
            config.termination = Some(solverforge_config::TerminationConfig {
                step_count_limit: Some(LIMIT),
                ..Default::default()
            });
            solverforge_solver::try_run_solver_with_config_and_search(
                self,
                |_| (),
                descriptor(&assignment_variables()),
                |plan, _| entity_count(plan),
                runtime,
                config,
                |_| (),
                provenance,
                |_, _| Ok(assignment_context().defaults()),
            )
            .map(|_| ())
        }
    }

    #[test]
    fn assignment_adaptive_defaults_obey_the_session_limit() {
        static MANAGER: SolverManager<Plan> = SolverManager::new();
        let (_, mut events) = MANAGER.solve(unassigned_plan(ROWS)).unwrap();
        loop {
            match events.blocking_recv().expect("missing terminal event") {
                SolverEvent::Completed { metadata, solution } => {
                    assert_eq!(metadata.telemetry.step_count, LIMIT);
                    assert_eq!(solution.vehicles.len(), ROWS);
                    assert!(solution.vehicles.iter().all(|row| row.visits.len() == 1));
                    return;
                }
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
}

#[test]
fn assignment_adaptive_repeats_required_construction_and_interval_search() {
    let run = || assignment_search_result(&mut assignment_search_runner(), true);
    assert_eq!(run(), run());
}
