//! Generated lists without a domain meter can relocate between owners.
use solverforge::{Analyzable, SolverEvent, SolverManager};
#[path = "list_first_fit/bare/mod.rs"]
mod bare;
use bare::BarePlan;
static MANAGER: SolverManager<BarePlan> = SolverManager::new();
const FIRST_FIT_TOML: &str = r#"
environment_mode = "full_assert"
random_seed = 11
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 10
"#;
#[test]
fn overloaded_incumbent_can_move_stops_to_empty_routes() {
    for n in [100, 500, 1000] {
        let mut plan = BarePlan::new(n, n / 10, 12);
        plan.bare_routes[0].visits.extend(0..n);
        let initial = plan.analyze().score;
        let (id, mut rx) = MANAGER.solve(plan).unwrap();
        loop {
            match rx.blocking_recv().unwrap() {
                SolverEvent::Completed { solution, .. } => {
                    let score = solution.analyze().score;
                    assert_eq!(solution.score, Some(score));
                    assert!(score.hard() > initial.hard(), "{n}: {score:?}");
                    assert!(solution.bare_routes[0].visits.len() < n);
                    break;
                }
                SolverEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        MANAGER.delete(id).unwrap();
    }
}
