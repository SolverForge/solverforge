use std::cell::Cell;
use std::fmt;

use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;

use super::support::{distance, ListPlan};

thread_local! {
    static SOLUTION_CLONES: Cell<usize> = const { Cell::new(0) };
    static METER_CLONES: Cell<usize> = const { Cell::new(0) };
}

pub(super) struct PositionMetric(pub(super) bool);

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
    let plan = RuntimeListNeighborhoodPlan::from_compiled(
        kind,
        super::super::RuntimeListNeighborhoodSpec::from_config(kind, &selector).unwrap(),
        vec![static_slot().compiled],
        None,
    )
    .unwrap();
    assert!(std::ptr::eq(&*plan.kopt_patterns, THREE_OPT_RECONNECTIONS));
}

impl Clone for PositionMetric {
    fn clone(&self) -> Self {
        METER_CLONES.set(METER_CLONES.get() + 1);
        Self(false)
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
        assert!(self.0, "distance must use the original meter");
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
    reset_meter_clones();
    let model = RuntimeModel::new(vec![VariableSlot::List(native_slot())]);
    let VariableSlot::List(original) = &model.variables()[0] else {
        unreachable!()
    };
    let meter = std::ptr::from_ref(&original.cross_distance_meter);
    let context = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let solverforge_config::PhaseConfig::LocalSearch(explicit) = &config.phases[1] else {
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
    let graph = compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
        .unwrap();
    assert!(!graph.default_bindings().local_search_nodes.is_empty());
    let binding = &graph.default_bindings().list_slots[0];
    let crate::builder::context::RuntimeListSlot::Static { slot, .. } =
        binding.bind(graph.context().model().providers())
    else {
        unreachable!()
    };
    assert!(std::ptr::eq(&slot.cross_distance_meter, meter));
    let executor = CompiledRuntimeExecutor::new(graph);
    assert_eq!(meter_clones(), 0, "graph copied a meter");
    drop(executor.instantiate().unwrap());
    let mut runner = CompiledRuntimePhaseRunner::try_new(executor).unwrap();
    assert_eq!(meter_clones(), 0, "selector lowering copied a meter");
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
    assert_eq!(meter_clones(), 0, "search copied a meter");
    assert_eq!(scope.stats().moves_applied(), 6);
    for (index, policy) in [(0, "adaptive"), (2, "static")] {
        let plan = runner.take_phase_plan_for_test(index);
        assert!(plan.children[0]
            .attributes
            .iter()
            .any(|a| a.key == "search_policy" && a.value == policy));
    }
}
#[test]
fn dynamic_graph_keeps_the_original_access_through_construction_and_search() {
    use super::support::{descriptor, director, dynamic, initial_plan};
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
random_seed=11
[[phases]]
type="construction_heuristic"
construction_heuristic_type="first_fit"
[[phases]]
type="local_search"
[phases.termination]
step_count_limit=2
[phases.move_selector]
type="list_swap_move_selector"
"#,
    )
    .unwrap();
    let (dynamic, access) = dynamic::tracked_dynamic_slot(false);
    let owners = std::sync::Arc::strong_count(&access);
    let model: RuntimeModel<ListPlan, usize, PositionMetric, PositionMetric> =
        RuntimeModel::new(vec![VariableSlot::DynamicList(dynamic)]);
    let VariableSlot::DynamicList(slot) = &model.variables()[0] else {
        unreachable!()
    };
    let original = std::ptr::from_ref(slot);
    let context = SearchContext::new(descriptor(), model, Some(11)).unwrap();
    let graph = compile_runtime_graph(config, RuntimeGraphInput::new(context, NoDynamicExtensions))
        .unwrap();
    assert_eq!(std::sync::Arc::strong_count(&access), owners);
    let [binding] = graph.default_bindings().list_slots.as_slice() else {
        panic!("one list")
    };
    let crate::builder::context::RuntimeListSlot::Dynamic(slot) =
        binding.bind(graph.context().model().providers())
    else {
        unreachable!()
    };
    assert!(std::ptr::eq(original, &*slot));
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let mut input = initial_plan();
    input.routes[0].pop();
    let mut scope = SolverScope::new(director(input)).with_seed(11);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(scope.stats().moves_applied(), 3);
    assert_eq!(std::sync::Arc::strong_count(&access), owners);
}

#[test]
fn wildcard_keeps_native_and_dynamic_order_and_exact_targets_bind_their_own_row() {
    use super::support::{config, descriptor, dynamic_variable_slot, native_slot};
    use crate::builder::{RuntimeModel, VariableSlot};
    use crate::runtime::compiler::graph::{CompiledSelectorNode, ListLeafKind};
    use crate::runtime::compiler::slots::{compile_list_leaf, matching_list_slots, ListTarget};
    use solverforge_config::SelectionOrder;

    let descriptor = descriptor();
    let model = RuntimeModel::new(vec![
        VariableSlot::List(native_slot()),
        VariableSlot::DynamicList(dynamic_variable_slot()),
    ]);
    let slots = matching_list_slots(&model, &descriptor, &Default::default(), "wildcard").unwrap();
    assert_eq!(slots.len(), 2);
    let kind = ListLeafKind::Swap;
    for (index, slot) in slots.iter().enumerate() {
        assert_eq!(slot.declaration, index);
        assert_eq!(slot.identity().dynamic_identity.is_some(), index == 1);
        let CompiledSelectorNode::List { slots: exact, .. } = compile_list_leaf(
            kind,
            &config(kind),
            SelectionOrder::Original,
            None,
            ListTarget::Exact(&slot.identity()),
            "exact",
            &descriptor,
            &model,
        )
        .unwrap() else {
            panic!("expected list selector")
        };
        let [selected] = exact.as_slice() else {
            panic!("expected one exact match")
        };
        assert_eq!(selected.declaration, index);
        assert_eq!(selected.policy, 0); // First declaration in each policy table.
        assert!(
            matches!(
                selected.bind(model.providers()),
                crate::builder::context::RuntimeListSlot::Dynamic(_)
            ) == (index == 1)
        );
    }
}
