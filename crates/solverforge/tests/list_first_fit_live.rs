//! Live repair starts from a feasible incumbent; local search cannot mask the first result.
use solverforge::{Analyzable, ClosureProblemChange, SolverEvent, SolverManager};
#[path = "list_first_fit/bare/mod.rs"]
mod bare;
#[path = "list_first_fit/score_only/mod.rs"]
mod score_only;

const FIRST_FIT_TOML: &str = r#"
environment_mode = "full_assert"
random_seed = 11
[[phases]]
type = "construction_heuristic"
construction_heuristic_type = "first_fit"
[[phases]]
type = "local_search"
"#;

macro_rules! live_repair {
    ($test:ident, $model:path, $extra:literal) => {
        #[test]
        fn $test() {
            use $model as BarePlan;
            static MANAGER: SolverManager<BarePlan> = SolverManager::new();
            for n in [100, 500, 1000] {
                let (id, mut rx) = MANAGER.solve(BarePlan::new(n, n / 10, 12)).unwrap();
                let mut submitted = false;
                loop {
                    match rx.blocking_recv().unwrap() {
                        SolverEvent::BestSolution { metadata, solution } => {
                            let fresh = solution.analyze().score;
                            assert_eq!(Some(fresh), solution.score);
                            assert_eq!(fresh.hard(), 0);
                            let mut stops: Vec<_> = solution
                                .bare_routes
                                .iter()
                                .flat_map(|r| r.visits.iter().copied())
                                .collect();
                            stops.sort_unstable();
                            assert_eq!(stops, (0..n).collect::<Vec<_>>());
                            if metadata.telemetry.problem_changes_applied == 1 {
                                assert_eq!(solution.bare_routes.len(), n / 10 - 1);
                                break;
                            }
                            if submitted {
                                continue;
                            }
                            submitted = true;
                            assert_eq!(metadata.telemetry.moves_evaluated, n as u64 + $extra);
                            assert_eq!(metadata.telemetry.moves_applied, n as u64);
                            assert!(metadata.telemetry.score_calculations <= n as u64 + $extra + 2);
                            MANAGER
                                .add_problem_change(
                                    id,
                                    ClosureProblemChange::<BarePlan, _>::new(
                                        "remove full route",
                                        |d| {
                                            assert_eq!(
                                                {
                                                    let routes =
                                                        &mut d.working_solution_mut().bare_routes;
                                                    let full = routes
                                                        .iter()
                                                        .position(|r| r.visits.len() == 12)
                                                        .expect("full route");
                                                    routes.remove(full).visits.len()
                                                },
                                                12
                                            );
                                        },
                                    ),
                                )
                                .unwrap();
                        }
                        SolverEvent::Failed { error, .. } => panic!("{error}"),
                        SolverEvent::Cancelled { .. } | SolverEvent::Completed { .. } => {
                            panic!("early termination")
                        }
                        _ => {}
                    }
                }
                MANAGER.cancel(id).unwrap();
                while let Some(event) = rx.blocking_recv() {
                    if matches!(event, SolverEvent::Cancelled { .. }) {
                        break;
                    }
                }
                MANAGER.delete(id).unwrap();
            }
        }
    };
}
live_repair!(declared_limit_after_removal, bare::BarePlan, 0);
live_repair!(score_only_after_removal, score_only::BarePlan, 1);
