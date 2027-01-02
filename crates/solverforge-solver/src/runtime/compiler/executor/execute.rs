//! Canonical execution of prepared construction nodes.
//!
//! This module consumes only frozen graph data and solve-owned prepared
//! sources.  It does not rediscover a model, open a declaration callback, or
//! assemble a second phase tree. Every list branch delegates to the one
//! shared construction kernel, including the distinct Clarke-Wright
//! savings/merge/completion path.

use std::fmt;
use std::time::Duration;

use solverforge_config::ConstructionHeuristicConfig;
use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::Director;

use crate::builder::context::ListConstructionKernelError;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::JointBounds;
use crate::phase::construction::{
    build_scalar_group_construction, record_scalar_assignment_remaining,
    scalar_group_work_remaining, FrozenScalarOrMixedConstruction, ScalarOrMixedSlotOrder,
};
use crate::phase::Phase;
use crate::scope::{ProgressCallback, SolverScope, StepControlPolicy};

use super::super::graph::ListConstructionKind;
use super::super::types::CompiledListSlot;
use super::list_construction::{
    execute_runtime_list_cheapest_insertion, execute_runtime_list_clarke_wright,
    execute_runtime_list_k_opt, execute_runtime_list_regret_insertion,
    execute_runtime_list_round_robin,
};
use super::{
    ConstructionExecution, PreparedConstruction, PreparedListSlot, PreparedRuntimeExecution,
    RuntimeInstantiationError,
};
use crate::builder::ScalarGroupBinding;
use crate::descriptor::ResolvedVariableBinding;
use crate::phase::construction::ScalarConstructionSchedule;
use crate::runtime::compiler::DefaultRuntimeBindings;

/// Executes one explicitly prepared construction node.
///
/// The caller supplies the mutable per-solve prepared execution. A reached
/// list stage binds its source index by compact catalog entry exactly once,
/// validates current assignments, then uses the exact unassigned set as its
/// no-work authority. It never clones payloads, rebuilds the source-key map,
/// or invokes an unreached declaration callback.
/// `Default` is deliberately not accepted here: default construction is a
/// staged graph transition and is resolved by the runtime runner only after
/// each preceding boundary has completed.
pub(crate) fn execute_prepared_construction<
    S,
    V,
    DM,
    IDM,
    Extension,
    D,
    ProgressCb,
    K: std::borrow::Borrow<ConstructionHeuristicConfig>,
>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    construction: &PreparedConstruction<S, V, DM, IDM, K>,
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    required_only: bool,
    time_budget: Option<Duration>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> Result<ConstructionExecution, RuntimeInstantiationError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let (config, work) = construction.borrow_work(bindings, &providers.scalar_groups);
    execute_borrowed_construction(
        execution,
        work,
        (&bindings.list_slots[..], providers),
        config,
        required_only,
        time_budget,
        solver_scope,
    )
    .map(|(result, _)| result)
}

impl<S, V, DM, IDM, K: std::borrow::Borrow<ConstructionHeuristicConfig>>
    PreparedConstruction<S, V, DM, IDM, K>
{
    pub(super) fn borrow_work<'a>(
        &'a self,
        bindings: &'a DefaultRuntimeBindings<S, V, DM, IDM>,
        groups: &'a [ScalarGroupBinding<S>],
    ) -> (
        &'a ConstructionHeuristicConfig,
        BorrowedConstruction<'a, S, V, DM, IDM>,
    ) {
        use BorrowedConstruction as Work;
        let (config, work) = match self {
            PreparedConstruction::ScalarOrMixed {
                config,
                schedule,
                list_slots,
                slot_order,
            } => (
                config,
                Work::ScalarOrMixed {
                    schedule: *schedule,
                    list_slots,
                    slot_order,
                },
            ),
            PreparedConstruction::GroupedScalar {
                config,
                group_index,
            } => (
                config,
                Work::GroupedScalar {
                    group_index: *group_index,
                    group: &groups[*group_index],
                    scalar_bindings: &bindings.group_scalar_bindings,
                },
            ),
            PreparedConstruction::KOpt { config, slots } => (config, Work::KOpt(slots)),
            PreparedConstruction::RoundRobin { config, slots } => {
                (config, Work::List(ListConstructionKind::RoundRobin, slots))
            }
            PreparedConstruction::CheapestInsertion { config, slots } => (
                config,
                Work::List(ListConstructionKind::CheapestInsertion, slots),
            ),
            PreparedConstruction::RegretInsertion { config, slots } => (
                config,
                Work::List(ListConstructionKind::RegretInsertion, slots),
            ),
            PreparedConstruction::ClarkeWright { config, slots } => (
                config,
                Work::List(ListConstructionKind::ClarkeWright, slots),
            ),
        };
        (config.borrow(), work)
    }
}

/// One invocation borrows its model data from either a configured declaration
/// or the default bindings. Only source-backed lists use the mutable cache.
pub(super) enum BorrowedConstruction<'a, S, V, DM, IDM> {
    ScalarOrMixed {
        schedule: ScalarConstructionSchedule,
        list_slots: &'a [PreparedListSlot],
        slot_order: &'a [ScalarOrMixedSlotOrder],
    },
    GroupedScalar {
        group_index: usize,
        group: &'a ScalarGroupBinding<S>,
        scalar_bindings: &'a [ResolvedVariableBinding<S>],
    },
    KOpt(&'a [CompiledListSlot<S, V, DM, IDM>]),
    List(ListConstructionKind, &'a [PreparedListSlot]),
}

pub(super) fn execute_borrowed_construction<S, V, DM, IDM, Extension, D, ProgressCb>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    work: BorrowedConstruction<'_, S, V, DM, IDM>,
    (declarations, providers): (
        &[CompiledListSlot<S, V, DM, IDM>],
        &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    ),
    config: &ConstructionHeuristicConfig,
    required_only: bool,
    time_budget: Option<Duration>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> Result<(ConstructionExecution, bool), RuntimeInstantiationError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let control_policy = StepControlPolicy::for_required_construction(required_only);
    let mut rank_support = false;
    let result = execute_with_construction_termination(
        config,
        control_policy,
        time_budget,
        solver_scope,
        |solver_scope| match work {
            BorrowedConstruction::ScalarOrMixed {
                schedule,
                list_slots,
                slot_order,
            } => {
                if control_policy.should_terminate_construction(solver_scope) {
                    return Ok(false);
                }
                let mut active_list_slots = Vec::with_capacity(list_slots.len());
                for (old_index, prepared_slot) in list_slots.iter().copied().enumerate() {
                    let unassigned = execution.current_list_source_work(
                        prepared_slot,
                        &declarations[prepared_slot.catalog_index].bind(providers),
                        solver_scope.working_solution(),
                    )?;
                    if !unassigned.is_empty() {
                        active_list_slots.push((old_index, prepared_slot, unassigned));
                    }
                }
                let mut compact_list_indexes = vec![None; list_slots.len()];
                let frozen_list_slots = execution.mixed_list_sources(
                    declarations,
                    providers,
                    active_list_slots,
                    &mut compact_list_indexes,
                );
                let compact_slot_order = slot_order
                    .iter()
                    .filter_map(|entry| match entry {
                        ScalarOrMixedSlotOrder::Scalar { .. } => Some(*entry),
                        ScalarOrMixedSlotOrder::List {
                            list_index,
                            construction_slot_index,
                        } => compact_list_indexes[*list_index].map(|list_index| {
                            ScalarOrMixedSlotOrder::List {
                                list_index,
                                construction_slot_index: *construction_slot_index,
                            }
                        }),
                    })
                    .collect::<Vec<_>>();
                if compact_slot_order.is_empty() {
                    return Ok(false);
                }
                Ok(FrozenScalarOrMixedConstruction::new(
                    schedule,
                    config,
                    providers,
                    frozen_list_slots,
                    compact_slot_order,
                )
                .solve(solver_scope))
            }
            BorrowedConstruction::GroupedScalar {
                group_index,
                group,
                scalar_bindings,
            } => {
                if control_policy.should_terminate_construction(solver_scope) {
                    return Ok(false);
                }
                if !scalar_group_work_remaining(group, solver_scope.working_solution()) {
                    return Ok(false);
                }
                record_scalar_assignment_remaining(group, solver_scope);
                rank_support = required_only && execution.adaptive_construction;
                let mut phase = build_scalar_group_construction(
                    Some(config),
                    group_index,
                    group,
                    scalar_bindings,
                    required_only,
                    rank_support,
                );
                phase.solve(solver_scope);
                record_scalar_assignment_remaining(group, solver_scope);
                Ok(true)
            }
            BorrowedConstruction::KOpt(slots) => {
                for slot in slots {
                    if control_policy.should_terminate_construction(solver_scope) {
                        return Ok(false);
                    }
                    execute_runtime_list_k_opt(
                        &slot.bind(providers),
                        config.k,
                        control_policy,
                        solver_scope,
                    );
                }
                Ok(!slots.is_empty())
            }
            BorrowedConstruction::List(kind, slots) => execute_list_slots(
                execution,
                slots,
                (declarations, providers),
                control_policy,
                solver_scope,
                |slot, source_index, unassigned, control_policy, solver_scope| match kind {
                    ListConstructionKind::RoundRobin => execute_runtime_list_round_robin(
                        slot,
                        source_index,
                        unassigned,
                        control_policy,
                        solver_scope,
                    ),
                    ListConstructionKind::CheapestInsertion => {
                        execute_runtime_list_cheapest_insertion(
                            slot,
                            source_index,
                            unassigned,
                            joint_bounds(config),
                            control_policy,
                            solver_scope,
                        )
                    }
                    ListConstructionKind::RegretInsertion => execute_runtime_list_regret_insertion(
                        slot,
                        source_index,
                        unassigned,
                        joint_bounds(config),
                        control_policy,
                        solver_scope,
                    ),
                    ListConstructionKind::ClarkeWright => execute_runtime_list_clarke_wright(
                        slot,
                        source_index,
                        unassigned,
                        config
                            .savings_neighbors
                            .map(|k| usize::try_from(k.get()).unwrap_or(usize::MAX)),
                        control_policy,
                        solver_scope,
                    ),
                    ListConstructionKind::KOpt => {
                        unreachable!("K-opt borrows route declarations without binding a source")
                    }
                },
            ),
        },
    )?;
    Ok((result, rank_support))
}

/// Applies the configured construction termination overlay and captures its
/// outcome before the overlay is restored. This is the one place that turns a
/// child kernel's `ran` bit into an exact execution result, so callers never
/// mistake phase-local termination for an ordinary no-work result.
fn execute_with_construction_termination<S, D, ProgressCb>(
    config: &ConstructionHeuristicConfig,
    control_policy: StepControlPolicy,
    time_budget: Option<Duration>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
    work: impl FnOnce(&mut SolverScope<'_, S, D, ProgressCb>) -> Result<bool, RuntimeInstantiationError>,
) -> Result<ConstructionExecution, RuntimeInstantiationError>
where
    S: PlanningSolution,
    S::Score: ParseableScore,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    solver_scope.with_phase_termination(config.termination.as_ref(), time_budget, |solver_scope| {
        if control_policy.should_terminate_construction(solver_scope) {
            return Ok(ConstructionExecution::skipped_terminated());
        }
        let ran = work(solver_scope)?;
        if ran {
            Ok(ConstructionExecution::executed())
        } else if control_policy.should_terminate_construction(solver_scope) {
            Ok(ConstructionExecution::skipped_terminated())
        } else {
            Ok(ConstructionExecution::skipped_no_work())
        }
    })
}

/// Executes one configured list construction family in declaration order.
///
/// The callback type is monomorphized at the call site.  It is not a phase
/// factory or trait-object adapter: every invocation passes the exact
/// `RuntimeListSlot` and its borrowed prepared source to one concrete kernel.
fn execute_list_slots<S, V, DM, IDM, Extension, D, ProgressCb>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    slots: &[PreparedListSlot],
    (declarations, providers): (
        &[CompiledListSlot<S, V, DM, IDM>],
        &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    ),
    control_policy: StepControlPolicy,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
    execute: impl Fn(
        &crate::builder::context::RuntimeListSlot<'_, S, V, DM, IDM>,
        &mut crate::builder::context::RuntimeListSourceIndex<
            crate::builder::context::RuntimeListElement<V>,
        >,
        &[usize],
        StepControlPolicy,
        &mut SolverScope<'_, S, D, ProgressCb>,
    ) -> Result<(), ListConstructionKernelError>,
) -> Result<bool, RuntimeInstantiationError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let mut ran = false;
    for prepared_slot in slots {
        if control_policy.should_terminate_construction(solver_scope) {
            break;
        }
        let slot = &declarations[prepared_slot.catalog_index].bind(providers);
        let unassigned = execution.current_list_source_work(
            *prepared_slot,
            slot,
            solver_scope.working_solution(),
        )?;
        if unassigned.is_empty() {
            continue;
        }
        let source_index = execution.bound_list_source_mut(*prepared_slot);
        execute(
            slot,
            source_index,
            &unassigned,
            control_policy,
            solver_scope,
        )
        .map_err(|error| RuntimeInstantiationError {
            phase_index: prepared_slot.phase_index,
            kind: super::RuntimeInstantiationErrorKind::SourceRefresh {
                target: slot.identity(),
                error,
            },
        })?;
        ran = true;
    }
    Ok(ran)
}

/// Joint placement bounds a list construction phase gives element groups.
fn joint_bounds(config: &ConstructionHeuristicConfig) -> JointBounds {
    JointBounds::from_config(config.max_member_distance, config.max_group_owners)
}
