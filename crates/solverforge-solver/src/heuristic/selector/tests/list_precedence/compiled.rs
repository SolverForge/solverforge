use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::builder::{ListVariableSlot, RuntimeModel, SearchContext, VariableSlot};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::Phase;
use crate::scope::SolverScope;
use solverforge_config::{MoveThreadCount, SolverConfig};
use solverforge_core::ConstraintRef;
use solverforge_scoring::ListPrecedenceMakespanConstraint;

#[derive(Clone, Debug)]
struct Metric;
impl CrossEntityDistanceMeter<Plan> for Metric {
    fn distance(&self, _: &Plan, a: usize, i: usize, b: usize, j: usize) -> f64 {
        (a.abs_diff(b) + i.abs_diff(j)) as f64
    }
}
fn owner(_: &Plan, i: usize) -> Option<usize> {
    Some(usize::from(i == 4))
}
fn constraints(_: &Plan) -> ListPrecedenceMakespanConstraint<Plan> {
    ListPrecedenceMakespanConstraint::new(
        ConstraintRef::new("", "makespan"),
        0,
        element_count,
        |p, i| duration(p, &i),
        |p, i, out| successors(p, &i, out),
        entity_count,
        list_len,
        list_get,
    )
    .with_expected_owner(Some(owner))
}
fn solve(policy: &str, workers: usize, seed: u64) -> Vec<usize> {
    solve_with_tasks(policy, workers, seed, [1, 1, 1, 1, 10], None)
}
fn solve_with_tasks(
    policy: &str,
    workers: usize,
    seed: u64,
    durations: [usize; 5],
    predecessor: Option<usize>,
) -> Vec<usize> {
    solve_with_hooks(
        policy,
        workers,
        seed,
        durations,
        predecessor,
        duration,
        successors,
    )
}
fn solve_with_hooks(
    policy: &str,
    workers: usize,
    seed: u64,
    durations: [usize; 5],
    predecessor: Option<usize>,
    node_duration: fn(&Plan, &usize) -> usize,
    edges: fn(&Plan, &usize, &mut Vec<usize>),
) -> Vec<usize> {
    let mut cfg = SolverConfig::from_toml_str(&format!(
        r#"
random_seed = {seed}
search_policy = "{policy}"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
[phases.forager]
type = "first_accepted"
"#
    ))
    .unwrap();
    cfg.move_thread_count = if workers == 1 {
        MoveThreadCount::None
    } else {
        MoveThreadCount::Count(workers.try_into().unwrap())
    };
    let slot = ListVariableSlot::new(
        "Machine",
        element_count,
        |p| {
            p.machines
                .iter()
                .flat_map(|m| m.tasks.iter().copied())
                .collect()
        },
        list_len,
        list_remove,
        list_insert,
        list_get,
        list_set,
        list_reverse,
        sublist_remove,
        sublist_insert,
        ruin_remove,
        list_insert,
        index_to_element,
        |_, i| *i,
        entity_count,
        Metric,
        Metric,
        "tasks",
        0,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .with_precedence_hooks(Some(node_duration), Some(edges))
    .with_element_owner_fn(Some(|p, i| owner(p, *i)));
    let model = RuntimeModel::new(vec![VariableSlot::List(slot)]);
    let context = SearchContext::new(descriptor(), model, cfg.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let descriptor = descriptor();
    let plan = Plan {
        tasks: durations
            .into_iter()
            .enumerate()
            .map(|(i, duration)| Task {
                duration,
                next: if predecessor == Some(i) {
                    Some(3)
                } else {
                    (i == 3).then_some(4)
                },
            })
            .collect(),
        machines: vec![
            Machine {
                tasks: vec![0, 1, 2, 3],
            },
            Machine { tasks: vec![4] },
        ],
        score: None,
    };
    let c = constraints(&plan);
    let scored =
        ScoreDirector::with_replicas(plan, c, constraints, &descriptor, |p, _| entity_count(p));
    let mut scope = SolverScope::new(scored).with_seed(seed);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.stats().moves_applied(), 1);
    let score = scope.calculate_score();
    let p = scope.working_solution();
    assert_eq!(p.machines[1].tasks, [4]);
    assert_eq!(
        score,
        HardSoftScore::of(0, -(priority::makespan(p).unwrap() as i64))
    );
    p.machines[0].tasks.clone()
}
#[test]
fn compiled_precedence_borrows_only_matching_forward_labels() {
    use crate::heuristic::selector::list_kernel::CriticalAnalysis;
    fn other_edges(p: &Plan, i: &usize, out: &mut Vec<usize>) {
        // Same out-degree, different target, still acyclic.
        if *i == 0 {
            out.push(2);
        } else {
            successors(p, i, out);
        }
    }
    let run = |seed, duration_hook, edge_hook| {
        CriticalAnalysis::take_timing_counts();
        solve_with_hooks(
            "adaptive",
            1,
            seed,
            [5, 2, 2, 1, 10],
            Some(0),
            duration_hook,
            edge_hook,
        );
        CriticalAnalysis::take_timing_counts()
    };
    // The default union need not draw the precedence leaf on every seed.
    let seed = (0..32)
        .find(|&seed| run(seed, duration, successors) == (5, 0))
        .expect("the compiled selector never reused the scoring graph");
    assert_eq!(
        run(
            seed,
            |p, i| duration(p, i) + usize::from(*i == 4),
            successors
        ),
        (0, 5)
    );
    assert_eq!(run(seed, duration, other_edges), (0, 5));
}

#[test]
fn compiled_priority_preserves_ownership_and_advances_the_critical_successor() {
    let mut promoted = 0;
    for seed in 0..256 {
        let guided = solve("adaptive", 1, seed);
        use crate::heuristic::selector::list_kernel::FREEZE_PRIORITY;
        FREEZE_PRIORITY.set(true);
        let ordinary = solve("adaptive", 1, seed);
        FREEZE_PRIORITY.set(false);
        assert_eq!(solve("static", 1, seed), solve("static", 4, seed));
        if guided != ordinary {
            assert_eq!(guided, [3, 0, 1, 2]);
            assert_ne!(ordinary[0], 3);
            promoted += 1;
        }
        assert_eq!(guided, solve("adaptive", 4, seed));
    }
    assert!(promoted > 0);
}

#[test]
fn compiled_priority_moves_a_block_endpoint_after_its_predecessor() {
    let mut promoted = 0;
    for seed in 0..32 {
        let run = |workers| solve_with_tasks("adaptive", workers, seed, [5, 2, 2, 1, 10], Some(0));
        let guided = run(1);
        assert_eq!(guided, run(4));
        use crate::heuristic::selector::list_kernel::FREEZE_PRIORITY;
        FREEZE_PRIORITY.set(true);
        let ordinary = run(1);
        FREEZE_PRIORITY.set(false);
        if guided != ordinary {
            assert_eq!(guided, [0, 3, 1, 2]);
            promoted += 1;
        }
    }
    assert!(promoted > 0);
}
