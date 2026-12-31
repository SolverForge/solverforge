use crate::builder::search::custom::{NoDynamicExtensions, NoTypedExtensions};
use std::any::TypeId;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use solverforge_config::{
    ConstructionHeuristicConfig, ConstructionHeuristicType, CustomPhaseConfig, PhaseConfig,
    SolverConfig, TerminationConfig,
};
use solverforge_core::domain::{
    EntityClassId, EntityDescriptor, PlanningSolution, SolutionDescriptor, VariableDescriptor,
    VariableId,
};
use solverforge_core::score::SoftScore;
use solverforge_scoring::ScoreDirector;

use super::super::completion::publish_if_mandatory_complete;
use super::super::{
    execute_prepared_construction, execute_prepared_default_construction,
    take_runtime_execution_failure, CompiledRuntimePhaseRunner,
    ResolvedConstructionExecutionOutcome,
};
use super::*;
use crate::builder::search::CustomPhaseNode;
use crate::builder::{
    CustomSearchPhase, ListVariableSlot, RuntimeModel, SearchContext, VariableSlot,
};
use crate::heuristic::selector::nearby_list_change::DefaultCrossEntityDistanceMeter;
use crate::runtime::compiler::{
    compile_runtime_graph, DefaultPreconstructionStage, RuntimeGraphInput,
};
use crate::runtime_build_error::RuntimeBuildError;
use crate::scope::{ProgressCallback, SolverProgressKind, SolverProgressRef, SolverScope};
use crate::solver::Solver;

mod completion;
mod defaults;
mod grouped;
mod publication;
mod source_binding;

type Meter = DefaultCrossEntityDistanceMeter;
type Model = RuntimeModel<Plan, usize, Meter, Meter>;

static SOURCE_READS: AtomicUsize = AtomicUsize::new(0);
static SOURCE_KEY_CALLS: AtomicUsize = AtomicUsize::new(0);
static EXTENSION_BUILD_CALLS: AtomicUsize = AtomicUsize::new(0);
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn reset_source_calls() -> std::sync::MutexGuard<'static, ()> {
    let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    SOURCE_KEY_CALLS.store(0, Ordering::SeqCst);
    guard
}

#[derive(Clone, Debug)]
struct Plan {
    score: Option<SoftScore>,
    elements: Vec<usize>,
    routes: Vec<Vec<usize>>,
}

impl PlanningSolution for Plan {
    type Score = SoftScore;

    fn score(&self) -> Option<Self::Score> {
        self.score
    }

    fn set_score(&mut self, score: Option<Self::Score>) {
        self.score = score;
    }
}

fn descriptor() -> SolutionDescriptor {
    SolutionDescriptor::new("Plan", TypeId::of::<Plan>()).with_entity(
        EntityDescriptor::new("Vehicle", TypeId::of::<Vec<usize>>(), "vehicles")
            .with_logical_id(EntityClassId(0))
            .with_variable(VariableDescriptor::list("visits").with_logical_id(VariableId(0))),
    )
}

fn element_count(plan: &Plan) -> usize {
    plan.elements.len()
}

fn assigned(plan: &Plan) -> Vec<usize> {
    plan.routes.iter().flatten().copied().collect()
}

fn entity_count(plan: &Plan) -> usize {
    plan.routes.len()
}

fn list_len(plan: &Plan, entity: usize) -> usize {
    plan.routes[entity].len()
}

fn list_remove(plan: &mut Plan, entity: usize, position: usize) -> Option<usize> {
    (position < plan.routes[entity].len()).then(|| plan.routes[entity].remove(position))
}

fn construction_remove(plan: &mut Plan, entity: usize, position: usize) -> usize {
    plan.routes[entity].remove(position)
}

fn list_insert(plan: &mut Plan, entity: usize, position: usize, value: usize) {
    plan.routes[entity].insert(position, value);
}

fn list_get(plan: &Plan, entity: usize, position: usize) -> Option<usize> {
    plan.routes.get(entity)?.get(position).copied()
}

fn list_set(plan: &mut Plan, entity: usize, position: usize, value: usize) {
    plan.routes[entity][position] = value;
}

fn list_reverse(plan: &mut Plan, entity: usize, start: usize, end: usize) {
    plan.routes[entity][start..end].reverse();
}

fn sublist_remove(plan: &mut Plan, entity: usize, start: usize, end: usize) -> Vec<usize> {
    plan.routes[entity].drain(start..end).collect()
}

fn sublist_insert(plan: &mut Plan, entity: usize, position: usize, values: Vec<usize>) {
    plan.routes[entity].splice(position..position, values);
}

fn index_to_element(plan: &Plan, source_index: usize) -> usize {
    SOURCE_READS.fetch_add(1, Ordering::SeqCst);
    plan.elements[source_index]
}

fn counting_source_key(_: &Plan, value: &usize) -> usize {
    SOURCE_KEY_CALLS.fetch_add(1, Ordering::SeqCst);
    *value
}

fn route_values(plan: &Plan, entity: usize) -> Vec<usize> {
    plan.routes[entity].clone()
}

fn replace_route(plan: &mut Plan, entity: usize, route: Vec<usize>) {
    plan.routes[entity] = route;
}

fn depot(_: &Plan, _: usize) -> usize {
    0
}

fn distance(_: &Plan, _: usize, from: usize, to: usize) -> i64 {
    from.abs_diff(to) as i64
}

fn feasible(_: &Plan, _: usize, _: &[usize]) -> bool {
    true
}

fn model() -> Model {
    RuntimeModel::new(vec![VariableSlot::List(list_slot())])
}

fn list_slot() -> ListVariableSlot<Plan, usize, Meter, Meter> {
    ListVariableSlot::new(
        "Vehicle",
        element_count,
        assigned,
        list_len,
        list_remove,
        list_insert,
        list_get,
        list_set,
        list_reverse,
        sublist_remove,
        sublist_insert,
        construction_remove,
        list_insert,
        index_to_element,
        counting_source_key,
        entity_count,
        DefaultCrossEntityDistanceMeter,
        DefaultCrossEntityDistanceMeter,
        "visits",
        0,
        Some(route_values),
        Some(replace_route),
        Some(depot),
        Some(distance),
        Some(feasible),
        Some(depot),
        None,
        Some(distance),
        Some(feasible),
    )
    .with_savings_node_fn(|node| *node)
}

fn construction(heuristic: ConstructionHeuristicType) -> PhaseConfig {
    PhaseConfig::ConstructionHeuristic(ConstructionHeuristicConfig {
        construction_heuristic_type: heuristic,
        ..ConstructionHeuristicConfig::default()
    })
}

fn plan(elements: Vec<usize>, routes: Vec<Vec<usize>>) -> Plan {
    Plan {
        score: None,
        elements,
        routes,
    }
}

fn executor(
    config: &SolverConfig,
) -> CompiledRuntimeExecutor<
    Plan,
    usize,
    Meter,
    Meter,
    RuntimeGraphInput<Plan, usize, Meter, Meter, NoDynamicExtensions>,
> {
    let context = SearchContext::new(descriptor(), model(), config.resolved_random_seed())
        .expect("search context should bind");
    let graph = compile_runtime_graph(
        config.clone(),
        RuntimeGraphInput::new(context, NoDynamicExtensions),
    )
    .expect("test graph compiles");
    CompiledRuntimeExecutor::new(graph)
}
