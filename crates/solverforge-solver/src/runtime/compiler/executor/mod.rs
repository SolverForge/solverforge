//! Execution of one immutable compiled runtime graph.
//!
//! This module owns no schema discovery. It lowers frozen declarations into
//! the shared neighborhood kernels and executes the resulting phase sequence.

mod completion;
mod default_construction;
mod execute;
mod execution_record;
pub(crate) mod list_construction;
mod list_leaf;
pub(crate) use list_leaf::ListMoveHooks;
pub(crate) mod local_search;
mod partitioned;
mod prepared;
mod runner;
mod trace;

#[cfg(test)]
mod trace_tests;

pub(crate) use default_construction::execute_prepared_default_construction;
pub(crate) use execute::execute_prepared_construction;
pub(crate) use execution_record::{
    ConstructionExecution, DefaultConstructionStageExecutionRecord,
    DefaultRuntimeConstructionExecution, ResolvedConstructionExecutionOutcome,
    ResolvedConstructionExecutionStep,
};
pub(crate) use list_leaf::{
    contiguous_source_routes, CompiledListNeighborhoodLeafAdapter, RuntimeListMove,
    RuntimeListNeighborhoodCursor, RuntimeListNeighborhoodLeaf, RuntimeListNeighborhoodSpec,
    RuntimeListNeighborhoodStreamState,
};
pub(crate) use partitioned::PartitionPhases;
pub(crate) use prepared::{
    CompiledRuntimeExecutor, PreparedConstruction, PreparedDefaultRuntime, PreparedListSlot,
    PreparedRuntimeExecution, PreparedRuntimePhase, RuntimeInstantiationError,
    RuntimeInstantiationErrorKind,
};
pub(crate) use runner::{
    take_runtime_execution_failure, CompiledRuntimePhaseRunner, ScalarConstructionHandoff,
};
