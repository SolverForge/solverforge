use std::cell::Cell;
use std::fmt;

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

use super::support::{distance, ListPlan};

thread_local! {
    static SOLUTION_CLONES: Cell<usize> = const { Cell::new(0) };
    static METER_CLONES: Cell<usize> = const { Cell::new(0) };
}

pub(super) struct PositionMetric;

#[test]
fn three_opt_borrows_the_static_reconnections() {
    use super::super::RuntimeListNeighborhoodPlan;
    use super::support::{config, static_slot};
    use crate::heuristic::r#move::k_opt_reconnection::THREE_OPT_RECONNECTIONS;
    use crate::runtime::compiler::graph::ListLeafKind;
    use solverforge_config::MoveSelectorConfig;

    let kind = ListLeafKind::KOpt;
    let mut selector = config(kind);
    let MoveSelectorConfig::KOptMoveSelector(options) = &mut selector else {
        unreachable!()
    };
    options.k = 3;
    let plan =
        RuntimeListNeighborhoodPlan::from_compiled(kind, &selector, vec![static_slot()], None)
            .unwrap();
    assert!(std::ptr::eq(&*plan.kopt_patterns, THREE_OPT_RECONNECTIONS));
}

impl Clone for PositionMetric {
    fn clone(&self) -> Self {
        METER_CLONES.set(METER_CLONES.get() + 1);
        Self
    }
}

impl fmt::Debug for PositionMetric {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PositionMetric")
    }
}

impl CrossEntityDistanceMeter<ListPlan> for PositionMetric {
    fn distance(
        &self,
        _: &ListPlan,
        from_entity: usize,
        from_position: usize,
        to_entity: usize,
        to_position: usize,
    ) -> f64 {
        distance(from_entity, from_position, to_entity, to_position) as f64
    }
}

pub(super) fn record_solution_clone() {
    SOLUTION_CLONES.set(SOLUTION_CLONES.get() + 1);
}

pub(super) fn reset_solution_clones() {
    SOLUTION_CLONES.set(0);
}

pub(super) fn solution_clones() -> usize {
    SOLUTION_CLONES.get()
}

pub(super) fn reset_meter_clones() {
    METER_CLONES.set(0);
}

pub(super) fn meter_clones() -> usize {
    METER_CLONES.get()
}

#[test]
fn omitted_selectors_share_one_lowering_across_explicit_phases() {
    use super::support::{descriptor, director, initial_plan, native_slot};
    use crate::builder::search::custom::NoDynamicExtensions;
    use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
    use crate::phase::Phase;
    use crate::runtime::compiler::{
        compile_runtime_graph, executor::CompiledRuntimePhaseRunner, CompiledRuntimeExecutor,
        RuntimeGraphInput,
    };
    use crate::scope::SolverScope;
    use solverforge_config::SolverConfig;

    let config = SolverConfig::from_toml_str(
        r#"
random_seed = 11
[[phases]]
type = "local_search"
search_policy = "adaptive"
[phases.termination]
step_count_limit = 2
[[phases]]
type = "local_search"
[phases.termination]
step_count_limit = 2
best_score_limit = "999999"
[phases.move_selector]
type = "list_swap_move_selector"
[[phases]]
type = "local_search"
search_policy = "static"
[phases.termination]
step_count_limit = 2
"#,
    )
    .unwrap();
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let context = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let graph = compile_runtime_graph(
        &config,
        RuntimeGraphInput::new(context, NoDynamicExtensions),
    )
    .unwrap();
    assert!(!graph.default_bindings().local_search_nodes.is_empty());
    let solverforge_config::PhaseConfig::LocalSearch(explicit) = &graph.config().phases[1] else {
        unreachable!()
    };
    let limit = explicit
        .termination
        .as_ref()
        .unwrap()
        .best_score_limit
        .as_ref()
        .unwrap()
        .as_ptr();
    let executor = CompiledRuntimeExecutor::new(graph);
    // Isolate selector lowering from the list-source catalog's slot registration.
    reset_meter_clones();
    drop(executor.instantiate().unwrap());
    let registration = meter_clones();
    reset_meter_clones();
    let mut runner = CompiledRuntimePhaseRunner::try_new(executor).unwrap();
    assert_eq!(
        meter_clones(),
        registration,
        "selector lowering copied a meter"
    );
    assert_eq!(
        runner
            .local_limits_for_test(1)
            .best_score_limit
            .as_ref()
            .unwrap()
            .as_ptr(),
        limit,
        "lowering copied the phase limit"
    );
    let mut scope = SolverScope::new(director(initial_plan())).with_seed(11);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.stats().moves_applied(), 6);
    for (index, policy) in [(0, "adaptive"), (2, "static")] {
        let plan = runner.phase_plan_for_test(index);
        assert!(plan.children[0]
            .attributes
            .iter()
            .any(|a| a.key == "search_policy" && a.value == policy));
    }
}
