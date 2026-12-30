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
    observed(threads, limit, partition, false).0
}
type ResultRow = (TurnTrace, Vec<Vec<usize>>, u64, u64);
fn observed(
    threads: usize,
    limit: Option<u64>,
    partition: bool,
    trace: bool,
) -> (ResultRow, Vec<crate::SearchChoiceOutcome>) {
    use crate::stats::{
        CandidateTraceExecutionPolicy, CandidateTraceHeader, CandidateTracePhasePlan,
    };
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
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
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
    if trace {
        let empty = std::iter::empty::<(String, String)>;
        scope.enable_candidate_trace(
            CandidateTraceHeader::new(
                "accounting".into(),
                CandidateTraceExecutionPolicy::known("child", empty()),
                CandidateTracePhasePlan::known("child", empty(), vec![]),
                None,
            ),
            1,
        );
    }
    scope.start_solving();
    TURN_TRACE.set(Some(TurnTrace::default()));
    runner.solve(&mut scope);
    let rows = scope
        .stats()
        .snapshot()
        .candidate_trace
        .map(|t| t.search_choices().collect())
        .unwrap_or_default();
    (
        (
            TURN_TRACE.take().unwrap(),
            scope.working_solution().routes.clone(),
            scope.stats().score_calculations(),
            scope.stats().moves_applied(),
        ),
        rows,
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
#[test]
fn change_between_repair_selection_and_commit_discards_old_winner() {
    use super::support::ListPlan;
    use crate::manager::SolverRuntime;
    use crate::phase::localsearch::phase::REPAIR_PICKED;
    use crate::realtime::problem_change::ClosureProblemChange;
    use std::cell::Cell;
    thread_local! {
        static JOB:Cell<Option<SolverRuntime<ListPlan>>> = const {Cell::new(None)};
        static PICK:Cell<Option<u64>> = const {Cell::new(None)};
    }
    for threads in [1, 2, 4] {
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
type = "list_ruin_move_selector"
min_ruin_count = 1
max_ruin_count = 1
moves_per_step = 8
entity_class = "Vehicle"
variable_name = "visits"
[[phases.move_selector.selectors]]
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
        let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
        let descriptor = descriptor();
        let scored = solverforge_scoring::ScoreDirector::with_replicas(
            initial_plan(),
            (),
            |_| (),
            &descriptor,
            |plan, index| usize::from(index == 0) * plan.routes.len(),
        );
        let runtime = SolverRuntime::detached();
        let mut scope = SolverScope::new(scored)
            .with_seed(11)
            .with_runtime(Some(runtime));
        scope.start_solving();
        JOB.set(Some(runtime));
        REPAIR_PICKED.set(Some(|generation| {
            PICK.set(Some(generation));
            JOB.take()
                .unwrap()
                .submit_problem_change_for_test(Box::new(ClosureProblemChange::<ListPlan, _>::new(
                    "exchange owners",
                    |d| d.working_solution_mut().routes.swap(0, 1),
                )))
                .unwrap();
        }));
        runner.solve(&mut scope);
        let generation = PICK.take().expect("repair selected");
        assert_eq!(
            scope.stats().moves_applied(),
            48,
            "no stale commit before restart"
        );
        assert_eq!(scope.working_solution_generation(), generation + 1 + 48);
    }
}
#[test]
fn truncated_trace_balances_cartesian_score_work() {
    for limit in [None, Some(3), Some(9), Some(16), Some(73)] {
        let mut baseline = None;
        for workers in [1, 2, 4] {
            let (result, mut rows) = observed(workers, limit, false, true);
            assert_eq!(result, run(workers, limit));
            // The root union accounts for both branches inclusively.
            let root = rows.last().unwrap().node;
            rows.retain(|row| row.node == root);
            assert_eq!(rows.len(), 2);
            assert_eq!(rows.iter().map(|r| r.commits).sum::<u64>(), result.3);
            let charged = rows
                .iter()
                .map(|r| r.work.scores + r.speculative_work.scores)
                .sum::<u128>();
            assert_eq!(
                // Initial incumbent and local-search entry are outside the union.
                charged + 2,
                u128::from(result.2),
                "{workers} {limit:?} {rows:?}"
            );
            for row in &mut rows {
                row.speculative_attempts = 0;
                row.speculative_work = crate::stats::choice::Cost::default().into();
            }
            assert_eq!(baseline.get_or_insert_with(|| rows.clone()), &rows);
        }
    }
}

#[test]
fn vnd_repair_charges_inner_scores_and_discards_incomplete_trials() {
    use super::support::ListPlan;
    use solverforge_core::{score::SoftScore, ConstraintRef, ImpactType};
    use solverforge_scoring::stream::collection_extract::{source, ChangeSource};
    use solverforge_scoring::{IncrementalUniConstraint, ScoreDirector};
    for limit in (3..=10).map(Some).chain([None]) {
        let mut cfg = SolverConfig::from_toml_str(
            r#"random_seed = 11
[[phases]]
type = "local_search"
local_search_type = "variable_neighborhood_descent"
[phases.termination]
step_count_limit = 1
[[phases.neighborhoods]]
type = "list_ruin_move_selector"
min_ruin_count = 2
max_ruin_count = 2
moves_per_step = 8
entity_class = "Vehicle"
variable_name = "visits"
"#,
        )
        .unwrap();
        let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
        let context = SearchContext::new(descriptor(), model, cfg.resolved_random_seed()).unwrap();
        let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
        let penalty = IncrementalUniConstraint::new(
            ConstraintRef::new("", "ascending pairs"),
            ImpactType::Penalty,
            source(
                (|p: &ListPlan| p.routes.as_slice()) as fn(&ListPlan) -> &[Vec<usize>],
                ChangeSource::Descriptor(0),
            ),
            |_: &ListPlan, _: &Vec<usize>| true,
            |route: &Vec<usize>| {
                SoftScore::of(route.windows(2).filter(|p| p[0] < p[1]).count() as i64)
            },
            false,
        );
        let scored =
            ScoreDirector::with_descriptor(initial_plan(), (penalty,), descriptor(), |p, index| {
                usize::from(index == 0) * p.routes.len()
            });
        let mut scope = SolverScope::new(scored).with_seed(11);
        scope.inphase_score_calc_count_limit = limit;
        scope.start_solving();
        runner.solve(&mut scope);
        let routes = &scope.working_solution().routes;
        if let Some(n) = limit {
            assert_eq!(scope.stats().score_calculations(), n);
            assert_eq!(scope.stats().moves_applied(), 0);
            assert_eq!(*routes, initial_plan().routes);
        } else {
            assert!(scope.stats().score_calculations() > 10);
            assert_eq!(scope.stats().moves_applied(), 1);
            assert!(
                routes
                    .iter()
                    .flat_map(|r| r.windows(2))
                    .filter(|p| p[0] < p[1])
                    .count()
                    < 6
            );
        }
    }
}
