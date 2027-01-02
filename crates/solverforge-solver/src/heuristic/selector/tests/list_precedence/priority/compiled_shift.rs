use super::*;
use crate::__bench::CompiledRuntimeRunner;
use crate::builder::{ListVariableSlot, RuntimeModel, SearchContext, VariableSlot};
use crate::heuristic::selector::list_kernel::{CriticalAnalysis, FREEZE_PRIORITY};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::phase::Phase;
use crate::scope::SolverScope;
use solverforge_config::SolverConfig;
use solverforge_core::ConstraintRef;

#[derive(Clone, Debug)]
struct Metric;
impl CrossEntityDistanceMeter<Plan> for Metric {
    fn distance(&self, _: &Plan, a: usize, i: usize, b: usize, j: usize) -> f64 {
        (a.abs_diff(b) + i.abs_diff(j)) as f64
    }
}
fn owner(_: &Plan, i: usize) -> Option<usize> {
    Some(i.saturating_sub(4))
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

fn plan() -> Plan {
    // Task 1 waits for 8. The three tails through 2, 3 and 4 all finish
    // at 18. Only crossing all three releases them into the idle interval;
    // task 9 then sets the independent lower bound of 15.
    let tasks = [1, 3, 1, 1, 1, 9, 8, 7, 5, 15]
        .into_iter()
        .enumerate()
        .map(|(i, duration)| Task {
            duration,
            next: match i {
                2..=4 => Some(i + 3),
                8 => Some(1),
                _ => None,
            },
        })
        .collect();
    let machines = std::iter::once(Machine {
        tasks: vec![0, 1, 2, 3, 4],
    })
    .chain((5..=9).map(|i| Machine { tasks: vec![i] }))
    .collect();
    Plan {
        tasks,
        machines,
        score: None,
    }
}

fn first_step(seed: u64, frozen: bool) -> (usize, [usize; 5], (usize, usize)) {
    let mut cfg = SolverConfig::from_toml_str(&format!(
        r#"
random_seed = {seed}
search_policy = "adaptive"
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 1
[phases.forager]
type = "first_accepted"
"#
    ))
    .unwrap();
    cfg.move_thread_count = solverforge_config::MoveThreadCount::None;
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
    .with_precedence_hooks(Some(duration), Some(successors))
    .with_element_owner_fn(Some(|p, i| owner(p, *i)));
    let model = RuntimeModel::new(vec![VariableSlot::List(slot)]);
    let context = SearchContext::new(descriptor(), model, cfg.resolved_random_seed()).unwrap();
    let mut runner = CompiledRuntimeRunner::compile(&mut cfg, context).unwrap();
    let descriptor = descriptor();
    let plan = plan();
    assert_eq!(makespan(&plan), Some(18));
    let c = constraints(&plan);
    let scored =
        ScoreDirector::with_replicas(plan, c, constraints, &descriptor, |p, _| entity_count(p));
    let mut scope = SolverScope::new(scored).with_seed(seed);
    scope.start_solving();
    CriticalAnalysis::take_timing_counts();
    let previous = FREEZE_PRIORITY.replace(frozen);
    runner.solve(&mut scope);
    FREEZE_PRIORITY.set(previous);
    let counts = CriticalAnalysis::take_timing_counts();
    assert_eq!(scope.stats().moves_applied(), 1);
    let score = scope.calculate_score();
    let p = scope.working_solution();
    for (machine, row) in p.machines.iter().enumerate().skip(1) {
        assert_eq!(row.tasks, [machine + 4]);
    }
    let span = makespan(p).unwrap();
    assert_eq!(score, HardSoftScore::of(0, -(span as i64)));
    (
        span,
        p.machines[0].tasks.as_slice().try_into().unwrap(),
        counts,
    )
}

#[test]
fn compiled_shift_releases_three_tied_tails_across_an_idle_boundary() {
    // Keep the default union and random stream identical. Only compare
    // openings where the precedence leaf consumed the director's labels.
    for seed in 0..32 {
        let (control, _, counts) = first_step(seed, true);
        if counts != (10, 0) || control <= 15 {
            continue;
        }
        let (guided, route, used) = first_step(seed, false);
        assert_eq!(used, counts);
        assert_eq!(route, [0, 2, 3, 4, 1]);
        assert_eq!(guided, 15);
        assert!(guided < control);
        return;
    }
    panic!("no precedence opening exposed the missed shift");
}
