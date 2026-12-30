//! Fallible per-solve instantiation of one immutable runtime graph.
//!
//! This layer has no phase assembly closure. It registers immutable list
//! declarations without enumerating them, eagerly creates explicitly selected
//! typed extensions once, and retains default runtime work as an unresolved
//! staged transition until construction has actually run.

use std::fmt;

use solverforge_config::PhaseConfig;

use solverforge_core::domain::PlanningSolution;

use crate::builder::RuntimeExtensionRegistry;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::{RuntimeConfig, RuntimeSource};

use super::super::graph::{CompiledRuntimeExtension, CompiledRuntimeGraph, CompiledRuntimePhase};
use super::super::types::RuntimeSlotId;
use crate::builder::context::ListConstructionKernelError;

mod types;

use super::partitioned::{PartitionedInstance, RuntimeExtensionInstance, SourceExtension};

pub(super) use types::prepare_construction;
use types::{register_construction, PreparedListSourceCatalog, PreparedLocalSearchMarker};
pub(crate) use types::{
    PreparedConstruction, PreparedDefaultRuntime, PreparedListSlot, PreparedRuntimeExecution,
    PreparedRuntimePhase,
};

/// One immutable graph plus the concrete extension registry that will be
/// instantiated once for each solve. It owns no solution or phase instance.
pub(crate) struct CompiledRuntimeExecutor<
    S,
    V,
    DM,
    IDM,
    H,
    C: RuntimeConfig = solverforge_config::SolverConfig,
> where
    S: PlanningSolution,
{
    graph: CompiledRuntimeGraph<S, V, DM, IDM, H, C>,
}

impl<S, V, DM, IDM, C: RuntimeConfig, H> CompiledRuntimeExecutor<S, V, DM, IDM, H, C>
where
    S: PlanningSolution,
{
    pub(crate) fn new(graph: CompiledRuntimeGraph<S, V, DM, IDM, H, C>) -> Self {
        Self { graph }
    }

    pub(crate) fn graph(&self) -> &CompiledRuntimeGraph<S, V, DM, IDM, H, C> {
        &self.graph
    }

    /// Consumes the executor and yields its immutable graph by ownership.
    /// The graph is built once per solve; consuming it lets the runner lower
    /// declarations without cloning slot vectors or provider plans.
    pub(crate) fn into_graph(self) -> CompiledRuntimeGraph<S, V, DM, IDM, H, C> {
        self.graph
    }
}

impl<S, V, DM, IDM, C: RuntimeConfig, H> CompiledRuntimeExecutor<S, V, DM, IDM, H, C>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    H: RuntimeSource<S, V, DM, IDM>,
{
    /// Registers one solve's structural source catalog and eagerly
    /// instantiates explicit extensions.
    ///
    /// A `DefaultRuntime` node stays unresolved: its child stages depend on
    /// construction results, so selecting K-opt from the initial state would
    /// be semantically wrong. The eventual executor records each reached,
    /// skipped, or not-reached stage in terminal trace provenance.
    pub(crate) fn instantiate(
        &self,
    ) -> Result<
        PreparedRuntimeExecution<S, V, DM, IDM, SourceExtension<S, V, DM, IDM, H>>,
        RuntimeInstantiationError,
    > {
        let slots = &self.graph.default_bindings().list_slots;
        let list_source_catalog =
            PreparedListSourceCatalog::new(slots.iter().map(|slot| slot.identity()));
        let mut phases = Vec::with_capacity(self.graph.phases().len());
        for (phase_index, phase) in self.graph.phases().iter().enumerate() {
            phases.push(self.instantiate_phase(phase_index, phase, &list_source_catalog)?);
        }
        let list_source_indices = (0..slots.len()).map(|_| None).collect();
        Ok(PreparedRuntimeExecution {
            adaptive_construction: self.graph.config().root().search_policy
                == Some(solverforge_config::SearchPolicy::Adaptive),
            phases,
            model: std::marker::PhantomData,
            list_source_catalog,
            list_source_indices,
        })
    }

    fn instantiate_phase(
        &self,
        phase_index: usize,
        phase: &CompiledRuntimePhase<S, V, DM, IDM>,
        sources: &PreparedListSourceCatalog,
    ) -> Result<
        PreparedRuntimePhase<Vec<PreparedListSlot>, SourceExtension<S, V, DM, IDM, H>>,
        RuntimeInstantiationError,
    > {
        match phase {
            CompiledRuntimePhase::Construction(construction) => {
                Ok(PreparedRuntimePhase::Construction(register_construction(
                    phase_index,
                    construction,
                    sources,
                )?))
            }
            CompiledRuntimePhase::LocalSearch(_) => {
                Ok(PreparedRuntimePhase::LocalSearch(PreparedLocalSearchMarker))
            }
            CompiledRuntimePhase::Extension(extension) => Ok(PreparedRuntimePhase::Extension(
                self.instantiate_extension(phase_index, extension)?,
            )),
            CompiledRuntimePhase::DefaultRuntime => Ok(PreparedRuntimePhase::DefaultRuntime(
                PreparedDefaultRuntime { phase_index },
            )),
        }
    }

    fn instantiate_extension(
        &self,
        phase_index: usize,
        extension: &CompiledRuntimeExtension,
    ) -> Result<SourceExtension<S, V, DM, IDM, H>, RuntimeInstantiationError> {
        match (extension, &self.graph.config().phases()[phase_index]) {
            (CompiledRuntimeExtension::Custom, PhaseConfig::Custom(config)) => {
                let name = &config.name;
                self.graph
                    .extensions()
                    .instantiate_custom(name, self.graph.context())
                    .map(RuntimeExtensionInstance::Custom)
                    .ok_or_else(|| RuntimeInstantiationError {
                        phase_index,
                        kind: RuntimeInstantiationErrorKind::MissingInstantiatedCustomExtension {
                            name: name.clone(),
                        },
                    })
            }
            (CompiledRuntimeExtension::Partitioned, PhaseConfig::PartitionedSearch(config)) => {
                let name = config.partitioner.as_ref().expect("validated partitioner");
                self.graph
                    .extensions()
                    .instantiate_partitioner(name, self.graph.context())
                    .map(|partitioner| {
                        RuntimeExtensionInstance::Partitioned(PartitionedInstance::new(
                            partitioner,
                            config,
                        ))
                    })
                    .ok_or_else(|| RuntimeInstantiationError {
                        phase_index,
                        kind: RuntimeInstantiationErrorKind::MissingInstantiatedPartitioner {
                            name: name.clone(),
                        },
                    })
            }
            _ => unreachable!("compiled extension must match its phase declaration"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RuntimeInstantiationError {
    pub(crate) phase_index: usize,
    pub(crate) kind: RuntimeInstantiationErrorKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeInstantiationErrorKind {
    SourceBinding {
        target: RuntimeSlotId,
        error: ListConstructionKernelError,
    },
    /// A reached source-backed construction kernel could not reconcile the
    /// current assignment with its already-bound declaration stream. This is
    /// execution-time work, never an eager graph-preparation failure.
    SourceRefresh {
        target: RuntimeSlotId,
        error: ListConstructionKernelError,
    },
    MissingRegisteredSource {
        target: RuntimeSlotId,
    },
    MissingInstantiatedCustomExtension {
        name: String,
    },
    MissingInstantiatedPartitioner {
        name: String,
    },
}

impl fmt::Display for RuntimeInstantiationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "runtime graph instantiation at phase {}: ",
            self.phase_index
        )?;
        match &self.kind {
            RuntimeInstantiationErrorKind::SourceBinding { target, error } => {
                write!(f, "{target} source binding failed: {error:?}")
            }
            RuntimeInstantiationErrorKind::SourceRefresh { target, error } => {
                write!(f, "{target} source assignment refresh failed: {error:?}")
            }
            RuntimeInstantiationErrorKind::MissingRegisteredSource { target } => {
                write!(f, "{target} had no registered source declaration")
            }
            RuntimeInstantiationErrorKind::MissingInstantiatedCustomExtension { name } => {
                write!(
                    f,
                    "compiled custom extension `{name}` was no longer instantiable"
                )
            }
            RuntimeInstantiationErrorKind::MissingInstantiatedPartitioner { name } => {
                write!(
                    f,
                    "compiled partitioned extension `{name}` was no longer instantiable"
                )
            }
        }
    }
}

impl std::error::Error for RuntimeInstantiationError {}

#[cfg(test)]
mod tests;
