//! Declaration-only transfer from typed model authoring into graph compilation.
//!
//! A `RuntimeGraphInput` owns exactly one descriptor-resolved search context
//! and one concrete extension registry. It contains no solve input, source
//! binding, phase instance, cursor, callback view, or cache entry.

use std::borrow::Borrow;

use solverforge_core::domain::PlanningSolution;

use crate::builder::context::RuntimeProviderRegistry;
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

    type Providers: Borrow<RuntimeProviderRegistry<S>> + Send;

    fn into_providers(self) -> Self::Providers;
    fn input(&self) -> &RuntimeGraphInput<S, V, DM, IDM, Self::Extensions>;
}

impl<S, V, DM, IDM, E> RuntimeSource<S, V, DM, IDM> for RuntimeGraphInput<S, V, DM, IDM, E>
where
    S: PlanningSolution,
    E: RuntimeExtensionRegistry<S, V, DM, IDM>,
{
    type Extensions = E;
    type Providers = RuntimeProviderRegistry<S>;

    fn into_providers(self) -> Self::Providers {
        self.context.into_runtime_provider_registry()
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
    type Providers = &'a RuntimeProviderRegistry<S>;

    fn into_providers(self) -> Self::Providers {
        self.context.model().runtime_provider_registry()
    }

    fn input(&self) -> &RuntimeGraphInput<S, V, DM, IDM, E> {
        self
    }
}

/// Only partitioned phases need the whole declaration for child compilation.
pub(crate) enum RunnerSource<S: PlanningSolution, V, DM, IDM, H: RuntimeSource<S, V, DM, IDM>> {
    Partitioned(Box<H>),
    Providers(H::Providers),
}

impl<S: PlanningSolution, V, DM, IDM, H: RuntimeSource<S, V, DM, IDM>>
    RunnerSource<S, V, DM, IDM, H>
{
    pub(crate) fn new(source: H, partitioned: bool) -> Self {
        if partitioned {
            Self::Partitioned(Box::new(source))
        } else {
            Self::Providers(source.into_providers())
        }
    }

    pub(crate) fn registry(&self) -> &RuntimeProviderRegistry<S> {
        match self {
            Self::Partitioned(source) => {
                source.input().context().model().runtime_provider_registry()
            }
            Self::Providers(registry) => registry.borrow(),
        }
    }

    pub(crate) fn into_providers(self) -> H::Providers {
        match self {
            Self::Partitioned(source) => source.into_providers(),
            Self::Providers(registry) => registry,
        }
    }
}
