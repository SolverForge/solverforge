use super::support::{descriptor, initial_plan, native_slot};
use crate::__bench::CompiledRuntimeRunner;
use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
use crate::phase::Phase;
use crate::scope::SolverScope;
use crate::stats::choice::{TurnTrace, TURN_TRACE};
use solverforge_config::{MoveThreadCount, SolverConfig};

fn run(threads: usize, limit: Option<u64>) -> (TurnTrace, Vec<Vec<usize>>, u64, u64) {
    solve(threads, limit, false)
}
fn solve(
    threads: usize,
    limit: Option<u64>,
    partition: bool,
) -> (TurnTrace, Vec<Vec<usize>>, u64, u64) {
    let mut cfg = SolverConfig::from_toml_str(
        r#"
random_seed = 11
search_policy = "adaptive"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 48
[phases.forager]
type = "first_accepted"
[phases.move_selector]
type = "union_move_selector"
[[phases.move_selector.selectors]]
type = "list_change_move_selector"
[[phases.move_selector.selectors]]
type = "cartesian_product_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_swap_move_selector"
[[phases.move_selector.selectors.selectors]]
type = "list_ruin_move_selector"
min_ruin_count = 2
max_ruin_count = 4
moves_per_step = 8
entity_class = "Vehicle"
variable_name = "visits"
"#,
    )
    .unwrap();
    cfg.move_thread_count = if threads == 1 {
        MoveThreadCount::None
    } else {
        MoveThreadCount::Count(threads.try_into().unwrap())
    };
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let context = SearchContext::new(descriptor(), model, cfg.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&cfg, context).unwrap();
    let descriptor = descriptor();
    let scored = solverforge_scoring::ScoreDirector::with_replicas(
        initial_plan(),
        (),
        |_| (),
        &descriptor,
        |plan, index| usize::from(index == 0) * plan.routes.len(),
    );
    let mut parent = SolverScope::new(super::support::director(initial_plan()));
    parent.inphase_score_calc_count_limit = limit.map(|n| n + 1);
    parent.calculate_score();
    let shared = parent.child_phase_budget();
    let mut scope = if partition {
        parent.child_config(Some(&shared)).build_scope(scored, 11)
    } else {
        let mut scope = SolverScope::new(scored).with_seed(11);
        scope.inphase_score_calc_count_limit = limit;
        scope
    };
    scope.start_solving();
    TURN_TRACE.set(Some(TurnTrace::default()));
    runner.solve(&mut scope);
    (
        TURN_TRACE.take().unwrap(),
        scope.working_solution().routes.clone(),
        scope.stats().score_calculations(),
        scope.stats().moves_applied(),
    )
}

#[test]
fn cartesian_repair_seeds_and_committed_debt_follow_consumption() {
    let (trace, routes, _, commits) = run(1, None);
    assert!(trace.seeds.windows(2).any(|p| p[0] != p[1]));
    assert!(trace.debts.windows(2).any(|p| p[0] != p[1]));
    assert_eq!(commits, 48);
    for workers in [2, 4] {
        let (actual, result, _, applied) = run(workers, None);
        assert_eq!(actual, trace);
        assert_eq!(result, routes);
        assert_eq!(applied, commits);
    }
}
#[test]
fn finite_cartesian_allowance_does_not_spend_a_speculative_repair() {
    let mut exercised = false;
    for limit in 3..=16 {
        let expected = run(1, Some(limit));
        assert_eq!(expected.2, limit);
        exercised |= !expected.0.seeds.is_empty() && expected.3 + 2 < limit;
        for workers in [2, 4] {
            assert_eq!(
                run(workers, Some(limit)),
                expected,
                "limit {limit}, workers {workers}"
            );
        }
    }
    assert!(exercised);
}
#[test]
fn partition_repair_respects_remaining_parent_scores() {
    for limit in 3..=16 {
        for workers in [1, 2, 4] {
            let child = solve(workers, Some(limit), true);
            assert_eq!(child.2, limit, "workers {workers}");
            assert_eq!(child, run(workers, Some(limit)));
        }
    }
}
