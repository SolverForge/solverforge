use crate::builder::context::provider::types::{
    RawProviderCandidate, RuntimeHostCompoundProvider, RuntimeProviderLimits,
};
use crate::builder::{RuntimeModel, SearchContext, VariableSlot};
use crate::heuristic::selector::move_selector::{MoveStreamContext, ResourceMoveCursor};
use crate::heuristic::selector::scalar_neighborhood::tests::{
    descriptor, scalar_director, slot, Plan,
};
use crate::phase::Phase;
use crate::runtime::compiler::{
    compile::compile_subgraph, compile_runtime_graph, executor::CompiledRuntimePhaseRunner,
    partition_child_config, CompiledRuntimeExecutor, RuntimeGraphInput,
};
use crate::runtime::provider_cursor_tests::draws::host_registry;
use crate::scope::SolverScope;
use solverforge_config::{
    CompoundConflictRepairMoveSelectorConfig, ConflictRepairMoveSelectorConfig,
    LimitedNeighborhoodConfig, LocalSearchConfig, LocalSearchType, MoveSelectorConfig,
    PartitionedSearchConfig, PhaseConfig, SolverConfig, TerminationConfig, UnionMoveSelectorConfig,
    UnionSelectionOrder,
};
use std::cell::RefCell;

#[derive(Debug, PartialEq, Eq)]
struct Storage(usize, Vec<usize>);

fn storage(names: &[String]) -> Storage {
    Storage(
        names.as_ptr() as usize,
        names.iter().map(|name| name.as_ptr() as usize).collect(),
    )
}

thread_local! {
    static PULLS: RefCell<Vec<Storage>> = const { RefCell::new(Vec::new()) };
}

struct Host;
impl RuntimeHostCompoundProvider<Plan> for Host {
    fn pull(&self, _: &Plan, limits: RuntimeProviderLimits<'_>) -> Vec<RawProviderCandidate> {
        let RuntimeProviderLimits::Repair { constraints, .. } = limits else {
            panic!()
        };
        assert!(
            constraints == ["known", "other"]
                || constraints == ["other", "unknown", "known", "other"]
        );
        PULLS.with_borrow_mut(|pulls| pulls.push(storage(constraints)));
        Vec::new()
    }
}

fn context() -> SearchContext<Plan> {
    let registry = host_registry(Host, Some(["other".into(), "known".into()].into()));
    let model = RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot())])
        .with_runtime_provider_registry(registry);
    SearchContext::new(descriptor(), model, Some(17)).unwrap()
}

fn repair(compound: bool) -> (MoveSelectorConfig, Storage) {
    let constraints = Vec::from(["other", "unknown", "known", "other"].map(String::from));
    let original = storage(&constraints);
    let selector = if compound {
        MoveSelectorConfig::CompoundConflictRepairMoveSelector(
            CompoundConflictRepairMoveSelectorConfig {
                constraints,
                ..Default::default()
            },
        )
    } else {
        MoveSelectorConfig::ConflictRepairMoveSelector(ConflictRepairMoveSelectorConfig {
            constraints,
            ..Default::default()
        })
    };
    (selector, original)
}

fn nested() -> (MoveSelectorConfig, [Storage; 2]) {
    let (left, first) = repair(false);
    let (right, second) = repair(true);
    let selector = MoveSelectorConfig::UnionMoveSelector(UnionMoveSelectorConfig {
        selection_order: Some(UnionSelectionOrder::Sequential),
        selectors: vec![
            left,
            MoveSelectorConfig::LimitedNeighborhood(LimitedNeighborhoodConfig {
                selected_count_limit: 2,
                selector: Box::new(right),
            }),
        ],
        ..Default::default()
    });
    (selector, [first, second])
}

fn config(selector: Option<MoveSelectorConfig>) -> SolverConfig {
    SolverConfig {
        random_seed: Some(17),
        phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            move_selector: selector,
            termination: Some(TerminationConfig {
                step_count_limit: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        })],
        ..Default::default()
    }
}

#[test]
fn host_borrows_original_repair_names_in_root_and_partition_neighborhoods() {
    let (context, extensions) = context().defaults().into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let (root, expected) = nested();
    let config = config(Some(root));
    let (left, first) = repair(true);
    let (right, [second, third]) = nested();
    let partition = PartitionedSearchConfig {
        child_phases: vec![PhaseConfig::LocalSearch(LocalSearchConfig {
            local_search_type: LocalSearchType::VariableNeighborhoodDescent,
            neighborhoods: vec![left, right],
            ..Default::default()
        })],
        ..Default::default()
    };
    let child = partition_child_config(&config, &partition);
    let graph = compile_subgraph(&child, &input, &mut false).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let mut scope = SolverScope::new(scalar_director(vec![Some(0)], vec![1])).with_seed(17);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(PULLS.take(), [first, second, third]);
    drop(runner);
    let graph = compile_runtime_graph(config, input).unwrap();
    let mut runner =
        CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    let mut scope = SolverScope::new(scalar_director(vec![Some(0)], vec![1])).with_seed(17);
    scope.start_solving();
    runner.solve(&mut scope);
    assert_eq!(PULLS.take(), expected);
}

#[test]
fn standalone_reopens_borrow_configured_and_generated_repair_names() {
    for omitted in [false, true] {
        let (context, extensions) = context().defaults().into_runtime_parts();
        let (selector, explicit) = nested();
        let graph = compile_runtime_graph(
            config((!omitted).then_some(selector)),
            RuntimeGraphInput::new(context, extensions),
        )
        .unwrap();
        let expected = if omitted {
            let plan = graph.default_bindings().local_search_plan.as_ref().unwrap();
            let names = plan
                .selectors
                .iter()
                .find_map(|declaration| match &declaration.config {
                    MoveSelectorConfig::CompoundConflictRepairMoveSelector(repair) => {
                        Some(&repair.constraints)
                    }
                    _ => None,
                })
                .unwrap();
            vec![storage(names)]
        } else {
            Vec::from(explicit)
        };
        let runner =
            CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
        let (mut state, mut resources) = runner.into_first_local_search().unwrap();
        let mut director = scalar_director(vec![Some(0)], vec![1]);
        for _ in 0..2 {
            let mut phase = resources.bind();
            let mut cursor = state.open_cursor_with_resources(
                &mut phase,
                &director,
                MoveStreamContext::default(),
            );
            assert!(PULLS.take().is_empty());
            while cursor
                .next_candidate_with_resources(&mut director, &mut phase)
                .is_some()
            {}
            assert_eq!(PULLS.take(), expected);
        }
    }
}
