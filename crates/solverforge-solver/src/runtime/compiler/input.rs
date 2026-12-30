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
}

impl<S, V, DM, IDM, E> RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
{
    pub(crate) fn new(context: SearchContext<S, V, DM, IDM>, extensions: E) -> Self {
        Self {
            context,
            extensions,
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

/// Partitioned phases compile child graphs and named construction borrows model groups.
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
fn ordinary_runner_releases_variables_without_providers() {
    use crate::heuristic::selector::scalar_neighborhood::tests::{descriptor, tracked_slot, Plan};
    use crate::{RuntimeModel, VariableSlot};
    use std::sync::Arc;

    let (slot, access) = tracked_slot();
    let owners = Arc::strong_count(&access);
    let model = RuntimeModel::new(vec![VariableSlot::DynamicScalar(slot)]);
    let context: SearchContext<Plan> = SearchContext::new(descriptor(), model, None).unwrap();
    let (context, extensions) = context.defaults().into_runtime_parts();
    let runner = RunnerSource::new(RuntimeGraphInput::new(context, extensions), false);
    assert!(runner.providers().registry.is_empty());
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
