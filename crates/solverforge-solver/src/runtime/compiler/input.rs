//! Declaration-only transfer from typed model authoring into graph compilation.
//!
//! A `RuntimeGraphInput` owns exactly one descriptor-resolved search context
//! and one concrete extension registry. It contains no solve input, source
//! binding, phase instance, cursor, callback view, or cache entry.

use std::borrow::Borrow;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::ProviderStorage;
use crate::builder::{RuntimeExtensionRegistry, SearchContext};

/// One typed or dynamic runtime declaration ready for immutable compilation.
///
/// This replaces the old phase-builder closure as the handoff from model
/// authoring. The compiler consumes it once, freezes structural semantics, and
/// leaves per-solve binding to [`super::CompiledRuntimeExecutor`].
pub(crate) struct RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
{
    context: SearchContext<S, V, DM, IDM>,
    extensions: E,
    #[cfg(test)]
    pub(super) observe_partition: Option<fn(&super::partitioned::PartitionConfig<'_>)>,
}

impl<S, V, DM, IDM, E> RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
{
    pub(crate) fn new(context: SearchContext<S, V, DM, IDM>, extensions: E) -> Self {
        Self {
            context,
            extensions,
            #[cfg(test)]
            observe_partition: None,
        }
    }

    pub(crate) fn context(&self) -> &SearchContext<S, V, DM, IDM> {
        &self.context
    }

    pub(crate) fn extensions(&self) -> &E {
        &self.extensions
    }
}

/// How a compiled graph and its runner hold their declaration: the top-level
/// solve owns its [`RuntimeGraphInput`]; a partition's child runner borrows
/// its parent's. Both resolve to the same input type, so a partition nested
/// in a partition compiles to the same runner type as its parent's child.
pub(crate) trait RuntimeSource<S, V, DM, IDM>
where
    S: PlanningSolution,
{
    type Extensions: RuntimeExtensionRegistry<S, V, DM, IDM>;

    type Providers: Borrow<ProviderStorage<S, V, DM, IDM>>;

    fn into_providers(self) -> Self::Providers;
    fn input(&self) -> &RuntimeGraphInput<S, V, DM, IDM, Self::Extensions>;
}

impl<S, V, DM, IDM, E> RuntimeSource<S, V, DM, IDM> for RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    type Extensions = E;
    type Providers = ProviderStorage<S, V, DM, IDM>;

    fn into_providers(self) -> Self::Providers {
        self.context.into_providers()
    }

    fn input(&self) -> &RuntimeGraphInput<S, V, DM, IDM, E> {
        self
    }
}

impl<'a, S, V, DM, IDM, E> RuntimeSource<S, V, DM, IDM> for &'a RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    type Extensions = E;
    type Providers = &'a ProviderStorage<S, V, DM, IDM>;

    fn into_providers(self) -> Self::Providers {
        self.context.model().providers()
    }

    fn input(&self) -> &RuntimeGraphInput<S, V, DM, IDM, E> {
        self
    }
}

/// Only partitioned phases need the full declaration to compile child graphs.
pub(crate) enum RunnerSource<S: PlanningSolution, V, DM, IDM, H: RuntimeSource<S, V, DM, IDM>> {
    Declaration(Box<H>),
    Providers(H::Providers),
}

impl<S: PlanningSolution, V, DM, IDM, H: RuntimeSource<S, V, DM, IDM>>
    RunnerSource<S, V, DM, IDM, H>
{
    pub(crate) fn new(source: H, needs_input: bool) -> Self {
        if needs_input {
            Self::Declaration(Box::new(source))
        } else {
            Self::Providers(source.into_providers())
        }
    }

    pub(crate) fn providers(&self) -> &ProviderStorage<S, V, DM, IDM> {
        match self {
            Self::Declaration(source) => source.input().context().model().providers(),
            Self::Providers(storage) => storage.borrow(),
        }
    }

    pub(crate) fn into_providers(self) -> H::Providers {
        match self {
            Self::Declaration(source) => source.into_providers(),
            Self::Providers(storage) => storage,
        }
    }
}

#[cfg(test)]
#[test]
fn provider_free_graph_borrows_original_scalar_slots_through_winner_replay() {
    use super::{
        compile_runtime_graph,
        executor::{local_search::RuntimeNeighborhoodMove, CompiledRuntimePhaseRunner},
        graph::{CompiledSelectorNode, CompiledSelectorNodeId},
        CompiledRuntimeExecutor,
    };
    use crate::builder::context::scalar_access::ScalarSlotRef;
    use crate::builder::selector::types::CompositionView;
    use crate::heuristic::selector::move_selector::{MoveStreamContext, ResourceMoveCursor};
    use crate::heuristic::selector::scalar_neighborhood::tests::{
        descriptor, scalar_director, tracked_slot, Plan,
    };
    use crate::{Move, RuntimeModel, ScalarVariableSlot, ValueSource, VariableSlot};
    use solverforge_config::{
        ChangeMoveConfig, LocalSearchConfig, MoveSelectorConfig, PhaseConfig, SelectionOrder,
        SolverConfig,
    };
    use std::sync::Arc;
    let (slot, access) = tracked_slot();
    let owners = Arc::strong_count(&access);
    // Same names, different coordinates. The explicit wildcard visits both
    // in declaration order; every generated family targets exactly one.
    let model = RuntimeModel::new(vec![
        VariableSlot::DynamicScalar(slot),
        VariableSlot::Scalar(ScalarVariableSlot::new(
            1,
            0,
            "Row",
            |_| 1,
            "value",
            |_, _, _| Some(0),
            |_, _, _, _| unreachable!(),
            ValueSource::CountableRange { from: 1, to: 2 },
            false,
        )),
    ]);
    let [VariableSlot::DynamicScalar(dynamic), VariableSlot::Scalar(native)] = model.variables()
    else {
        panic!()
    };
    let names = [
        (dynamic.entity_type_name, dynamic.variable_name),
        (native.entity_type_name, native.variable_name),
    ];
    let dynamic = std::ptr::from_ref(dynamic);
    let native = std::ptr::from_ref(native);
    let fixture = || SolverConfig {
        random_seed: Some(17),
        phases: vec![
            PhaseConfig::LocalSearch(LocalSearchConfig {
                move_selector: Some(MoveSelectorConfig::ChangeMoveSelector(ChangeMoveConfig {
                    selection_order: Some(SelectionOrder::Original),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            PhaseConfig::LocalSearch(LocalSearchConfig::default()),
        ],
        ..Default::default()
    };
    let config = fixture();
    let context: SearchContext<Plan> =
        SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let (context, extensions) = context.defaults().into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let child = compile_runtime_graph(fixture(), &input).unwrap();
    let bindings = child.default_bindings();
    let providers = input.context().model().providers();
    assert!(providers.registry.is_empty());
    assert!(
        matches!(bindings.scalar_slots[0].slot.bind(providers),ScalarSlotRef::Dynamic(slot) if std::ptr::eq(slot,dynamic))
    );
    assert!(
        matches!(bindings.scalar_slots[1].slot.bind(providers),ScalarSlotRef::Static(slot) if std::ptr::eq(slot,native))
    );
    let plan = bindings.local_search_plan.as_ref().unwrap();
    for id in plan
        .selectors
        .iter()
        .flat_map(|selector| &selector.slots)
        .chain(plan.excluded.iter().map(|entry| &entry.slot))
    {
        let (entity, variable) = names[id.descriptor_index];
        assert_eq!(id.entity_class.as_ptr(), entity.as_ptr());
        assert_eq!(id.variable_name.as_ptr(), variable.as_ptr());
    }
    let declarations = bindings.local_search_nodes.iter().map(|graph| {
        let CompiledSelectorNode::Scalar { slots, .. } = graph.node(CompiledSelectorNodeId::new(0))
        else {
            panic!()
        };
        let [slot] = slots.as_slice() else {
            panic!("default selector widened")
        };
        slot.0
    });
    assert!(declarations.eq([0, 0, 1, 1, 0, 0]));
    assert_eq!(Arc::strong_count(&access), owners);
    let child = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(child)).unwrap();
    assert!(std::ptr::eq(providers, child.source_for_test().providers()));
    assert_eq!(Arc::strong_count(&access), owners);
    drop(child);
    let graph = compile_runtime_graph(config, input).unwrap();
    assert_eq!(Arc::strong_count(&access), owners);
    let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    assert_eq!(Arc::strong_count(&access), owners);
    let (mut state, mut resources) = runner.into_first_local_search().unwrap();
    let mut resources = resources.bind();
    let mut director = scalar_director(vec![Some(0)], vec![1]);
    let mut cursor =
        state.open_cursor_with_resources(&mut resources, &director, MoveStreamContext::default());
    let first = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    let second = cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .unwrap();
    assert!(cursor
        .next_candidate_with_resources(&mut director, &mut resources)
        .is_none());
    let Some(CompositionView::Borrowed(crate::builder::selector::types::Resolved::Direct(
        RuntimeNeighborhoodMove::Scalar(mov),
    ))) = cursor.candidate(second)
    else {
        panic!()
    };
    assert!(matches!(mov.slot(),ScalarSlotRef::Static(slot) if std::ptr::eq(*slot,native)));
    assert!(cursor.release_candidate(second));
    let trial = cursor.candidate(first).unwrap();
    let undo = trial.do_move(&mut director);
    trial.undo_move(&mut director, undo);
    drop(trial);
    let winner = cursor.take_candidate(first);
    drop(cursor);
    let RuntimeNeighborhoodMove::Scalar(mov) = &winner else {
        panic!()
    };
    assert!(matches!(mov.slot(),ScalarSlotRef::Dynamic(slot) if std::ptr::eq(*slot,dynamic)));
    assert_eq!(Arc::strong_count(&access), owners);
    winner.do_move(&mut director);
    assert_eq!(
        mov.slot().current_value(director.working_solution(), 0),
        Some(1)
    );
}

#[cfg(test)]
#[test]
fn consuming_scalar_placer_moves_only_selected_payloads_in_declaration_order() {
    use super::{
        compile_runtime_graph, executor::CompiledRuntimePhaseRunner, CompiledRuntimeExecutor,
    };
    use crate::builder::context::scalar_access::ScalarSlotRef;
    use crate::heuristic::selector::move_selector::MoveCursor;
    use crate::heuristic::selector::scalar_neighborhood::tests::{
        descriptor, scalar_director, tracked_slot, Plan,
    };
    use crate::phase::construction::{
        descriptor_placer, EntityPlacer, EntityPlacerCursor, ScalarOrMixedSlotOrder,
    };
    use crate::{RuntimeModel, ScalarVariableSlot, ValueSource, VariableSlot};
    use solverforge_config::{
        ConstructionHeuristicConfig, ConstructionHeuristicType, PhaseConfig, SolverConfig,
        VariableTargetConfig,
    };
    use std::sync::Arc;
    let (slot, access) = tracked_slot();
    let owners = Arc::strong_count(&access);
    let model = RuntimeModel::new(vec![
        VariableSlot::Scalar(ScalarVariableSlot::new(
            1,
            0,
            "Other",
            |_| 1,
            "excluded",
            |_, _, _| None,
            |_, _, _, _| unreachable!(),
            ValueSource::Empty,
            false,
        )),
        VariableSlot::DynamicScalar(slot),
    ]);
    let VariableSlot::DynamicScalar(slot) = &model.variables()[1] else {
        panic!()
    };
    let original = std::ptr::from_ref(slot);
    let config = SolverConfig {
        phases: vec![PhaseConfig::ConstructionHeuristic(
            ConstructionHeuristicConfig {
                construction_heuristic_type: ConstructionHeuristicType::FirstFit,
                target: VariableTargetConfig {
                    entity_class: Some("Row".into()),
                    variable_name: None,
                },
                ..Default::default()
            },
        )],
        ..Default::default()
    };
    let context: SearchContext<Plan> =
        SearchContext::new(descriptor(), model, config.resolved_random_seed()).unwrap();
    let (context, extensions) = context.defaults().into_runtime_parts();
    let graph = compile_runtime_graph(config, RuntimeGraphInput::new(context, extensions)).unwrap();
    assert_eq!(Arc::strong_count(&access), owners);
    let runner = CompiledRuntimePhaseRunner::try_new(CompiledRuntimeExecutor::new(graph)).unwrap();
    assert!(
        matches!(runner.source_for_test().providers().slot(1), ScalarSlotRef::Dynamic(slot) if std::ptr::eq(slot,original))
    );
    assert_eq!(Arc::strong_count(&access), owners);
    let handoff = runner.into_first_scalar_construction().unwrap();
    assert_eq!(
        handoff.slot_order,
        [ScalarOrMixedSlotOrder::Scalar {
            construction_slot_index: 1
        }]
    );
    let [crate::builder::RuntimeScalarSlot::Dynamic(payload)] = handoff.scalar_slots.as_slice()
    else {
        panic!()
    };
    let director = scalar_director(vec![None], vec![3, 4]);
    let placer = descriptor_placer(&handoff.config, handoff.slot_order);
    let mut cursor = placer
        .bind(handoff.scalar_slots.as_slice())
        .open_cursor(&director);
    let mut placement = cursor
        .next_placement(&director, |_| false, || false)
        .unwrap();
    let candidates = placement.candidates_mut();
    let id = candidates
        .next_candidate(director.working_solution())
        .unwrap();
    let winner = candidates.take_candidate(id);
    cursor.recycle(placement);
    drop(cursor);
    assert_eq!(winner.value(), 3);
    assert!(matches!(winner.slot(),ScalarSlotRef::Dynamic(slot) if std::ptr::eq(slot,payload)));
    assert_eq!(Arc::strong_count(&access), owners);
    drop(handoff.scalar_slots);
    assert_eq!(Arc::strong_count(&access), owners - 1);
}

#[cfg(test)]
#[test]
fn dynamic_provider_payload_survives_owned_and_child_handoffs() {
    use crate::builder::context::scalar_access::ScalarSlotRef;
    use crate::heuristic::selector::scalar_neighborhood::tests::{descriptor, tracked_slot, Plan};
    use crate::{ConflictRepair, RuntimeModel, VariableSlot};
    use std::sync::Arc;

    let (slot, access) = tracked_slot();
    let owners = Arc::strong_count(&access);
    let model = RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot)])
        .with_conflict_repairs(vec![ConflictRepair::new("hard", |_, _| Vec::new())]);
    let VariableSlot::DynamicScalar(slot) = &model.variables()[0] else {
        panic!()
    };
    let original = std::ptr::from_ref(slot);
    let context: SearchContext<Plan> = SearchContext::new(descriptor(), model, None).unwrap();
    let (context, extensions) = context.defaults().into_runtime_parts();
    let input = RuntimeGraphInput::new(context, extensions);
    let parent = RunnerSource::new(input, true);
    let RunnerSource::Declaration(input) = &parent else {
        panic!()
    };
    let child = RunnerSource::new(input.as_ref(), false);
    assert!(std::ptr::eq(parent.providers(), child.providers()));
    let ScalarSlotRef::Dynamic(slot) = child.providers().frozen_slot(0) else {
        panic!()
    };
    assert!(std::ptr::eq(original, slot));
    assert_eq!(Arc::strong_count(&access), owners);
    let RunnerSource::Declaration(input) = parent else {
        panic!()
    };
    let ordinary = RunnerSource::new(*input, false);
    let ScalarSlotRef::Dynamic(slot) = ordinary.providers().frozen_slot(0) else {
        panic!()
    };
    assert!(std::ptr::eq(original, slot));
    assert_eq!(Arc::strong_count(&access), owners);
}
