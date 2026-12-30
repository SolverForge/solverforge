//! Staged execution of the omitted-construction profile.
//!
//! Each default boundary is resolved against the current working solution
//! and run through the same prepared dispatcher as explicit construction.

use std::fmt;
use std::time::Duration;

use solverforge_core::domain::PlanningSolution;
use solverforge_core::score::{ParseableScore, Score};
use solverforge_scoring::Director;

use crate::builder::context::list_access::ListAccess;
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::runtime::compiler::{DefaultConstructionStepKind, DefaultRuntimeBindings};
use crate::scope::{ProgressCallback, SolverScope};

use super::super::graph::ListConstructionKind;
use super::execute::{execute_borrowed_construction, BorrowedConstruction};
use super::{
    DefaultConstructionStageExecutionRecord, DefaultRuntimeConstructionExecution,
    PreparedDefaultRuntime, PreparedListSlot, PreparedRuntimeExecution,
    ResolvedConstructionExecutionOutcome, ResolvedConstructionExecutionStep,
    RuntimeInstantiationError,
};
use crate::phase::construction::ScalarOrMixedSlotOrder;

/// Executes the staged omitted-construction profile through the same prepared
/// dispatcher as an explicitly configured construction phase.
///
/// Each boundary is resolved against the current working solution. Structural
/// list declarations were registered before phase execution, but a reached
/// source-backed child binds and validates its source before deciding whether
/// work remains. Stage resolution can therefore choose Clarke-Wright,
/// assignment, or K-opt without rebuilding model metadata. In particular, the
/// post-construction K-opt boundary observes routes only after preceding
/// construction stages.
pub(crate) fn execute_prepared_default_construction<S, V, DM, IDM, Extension, D, ProgressCb>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    default: &PreparedDefaultRuntime,
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> Result<DefaultRuntimeConstructionExecution, RuntimeInstantiationError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let mut record = DefaultRuntimeConstructionExecution::default();
    for stage in crate::runtime::compiler::DefaultPreconstructionStage::ORDERED {
        let resolved =
            if stage == crate::runtime::compiler::DefaultPreconstructionStage::ListCompletion {
                let needs_completion = list_slots_needing_completion(
                    execution,
                    default,
                    bindings,
                    providers,
                    record.stages.last(),
                    solver_scope.working_solution(),
                );
                super::super::defaults::resolve_default_list_completion(
                    bindings,
                    providers,
                    &needs_completion,
                )
            } else {
                super::super::defaults::resolve_default_preconstruction_stage(
                    bindings,
                    providers,
                    stage,
                    solver_scope.working_solution(),
                )
            };
        record.push(execute_resolved_default_construction_plan(
            execution,
            default,
            bindings,
            providers,
            resolved,
            solver_scope,
        )?);
    }

    let resolved = super::super::defaults::resolve_default_postconstruction_kopt(
        bindings,
        providers,
        solver_scope.working_solution(),
    );
    record.push(execute_resolved_default_construction_plan(
        execution,
        default,
        bindings,
        providers,
        resolved,
        solver_scope,
    )?);
    Ok(record)
}

/// Which list slots the list completion stage must place, from the list
/// construction stage that just ran: only Clarke-Wright can leave elements
/// unassigned without being terminated, so only a slot whose Clarke-Wright
/// child executed has its remaining source work read.
fn list_slots_needing_completion<S, V, DM, IDM, Extension>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    default: &PreparedDefaultRuntime,
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    list_construction: Option<&DefaultConstructionStageExecutionRecord>,
    solution: &S,
) -> Vec<bool>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
{
    let steps = list_construction.map_or(&[][..], |stage| stage.steps.as_slice());
    let mut needs_completion = vec![false; bindings.list_slots.len()];
    for (list_index, (needs, (slot, step))) in needs_completion
        .iter_mut()
        .zip(bindings.list_slots.iter().zip(steps))
        .enumerate()
    {
        let clarke_wright_ran = step.kind
            == DefaultConstructionStepKind::ListConstruction(
                solverforge_config::ConstructionHeuristicType::ListClarkeWright,
            )
            && step.outcome == ResolvedConstructionExecutionOutcome::Executed;
        if clarke_wright_ran {
            // The source is bound by the construction that just ran, so
            // comparing list lengths with it reads no element keys.
            let source = PreparedListSlot::new(default.phase_index, list_index);
            let source_len = execution.bound_list_source_mut(source).source_count();
            let slot = &slot.bind(providers);
            let assigned: usize = (0..ListAccess::entity_count(slot, solution))
                .map(|entity| ListAccess::list_len(slot, solution, entity))
                .sum();
            *needs = assigned < source_len;
        }
    }
    needs_completion
}

/// Share of a time-limited solve, in percent, after which the optional
/// assignment pass stops so local search keeps the rest of the budget. On
/// the rostering bench a fifth lets the pass finish in a 60 s solve, where a
/// tenth already costs quality, and still frees a 10 s solve for search.
/// Optional rows stay reachable to local search's optional-assignment moves.
const OPTIONAL_CONSTRUCTION_BUDGET_PERCENT: u32 = 20;

/// The optional pass's remaining share of the scope's time span, or `None`
/// when no time limit applies. The span is the solver-active time so far plus
/// the remaining time, so a top-level solve shares its time limit and a
/// partition shares the time its inherited deadline leaves it.
pub(super) fn optional_construction_budget<S, D, ProgressCb>(
    solver_scope: &SolverScope<'_, S, D, ProgressCb>,
) -> Option<Duration>
where
    S: PlanningSolution,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let elapsed = solver_scope.elapsed().unwrap_or_default();
    let span = elapsed + solver_scope.remaining_time()?;
    let share = span * OPTIONAL_CONSTRUCTION_BUDGET_PERCENT / 100;
    Some(share.saturating_sub(elapsed))
}

fn execute_resolved_default_construction_plan<S, V, DM, IDM, Extension, D, ProgressCb>(
    execution: &mut PreparedRuntimeExecution<S, V, DM, IDM, Extension>,
    default: &PreparedDefaultRuntime,
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    providers: &crate::builder::context::ProviderStorage<S, V, DM, IDM>,
    resolved: crate::runtime::compiler::ResolvedDefaultConstructionPlan,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> Result<DefaultConstructionStageExecutionRecord, RuntimeInstantiationError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    S::Score: Score + Copy + Ord + ParseableScore,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let mut steps = Vec::with_capacity(resolved.steps.len());
    for step in resolved.steps {
        let time_budget = (step.kind == DefaultConstructionStepKind::AssignmentOptional)
            .then(|| optional_construction_budget(solver_scope))
            .flatten();
        let execution = with_default_construction(
            default.phase_index,
            step.kind,
            step.binding_index,
            bindings,
            &providers.scalar_groups,
            |work| {
                execute_borrowed_construction(
                    execution,
                    work,
                    (&bindings.list_slots[..], providers),
                    &step.config,
                    step.required_only,
                    time_budget,
                    solver_scope,
                )
            },
        )?;
        steps.push(ResolvedConstructionExecutionStep {
            kind: step.kind,
            reason: step.reason,
            required_only: step.required_only,
            target: step.target,
            list_policies: step.list_policies,
            time_budget_ms: time_budget.map(|budget| budget.as_millis() as u64),
            outcome: execution.outcome,
        });
    }
    let outcome = if steps
        .iter()
        .any(|step| step.outcome == ResolvedConstructionExecutionOutcome::Executed)
    {
        ResolvedConstructionExecutionOutcome::Executed
    } else if steps
        .iter()
        .any(|step| step.outcome == ResolvedConstructionExecutionOutcome::SkippedTerminated)
    {
        ResolvedConstructionExecutionOutcome::SkippedTerminated
    } else {
        ResolvedConstructionExecutionOutcome::SkippedNoWork
    };
    Ok(DefaultConstructionStageExecutionRecord {
        stage: resolved.stage,
        outcome,
        steps,
    })
}
/// Borrow a single frozen binding for the duration of a default invocation.
/// The one-entry source and scalar order slices live only on this stack.
pub(super) fn with_default_construction<S, V, DM, IDM, R>(
    phase_index: usize,
    kind: DefaultConstructionStepKind,
    index: usize,
    bindings: &DefaultRuntimeBindings<S, V, DM, IDM>,
    groups: &[crate::builder::ScalarGroupBinding<S>],
    run: impl FnOnce(BorrowedConstruction<'_, S, V, DM, IDM>) -> R,
) -> R {
    let source;
    let order;
    let work = match kind {
        DefaultConstructionStepKind::ListConstruction(_)
        | DefaultConstructionStepKind::ListCompletion => {
            source = PreparedListSlot::new(phase_index, index);
            let kind = match kind {
                DefaultConstructionStepKind::ListConstruction(heuristic) => {
                    ListConstructionKind::from_heuristic(heuristic).expect("default list heuristic")
                }
                _ => ListConstructionKind::CheapestInsertion,
            };
            BorrowedConstruction::List(kind, std::slice::from_ref(&source))
        }
        DefaultConstructionStepKind::ListKOpt => {
            BorrowedConstruction::KOpt(std::slice::from_ref(&bindings.list_slots[index]))
        }
        DefaultConstructionStepKind::AssignmentRequired
        | DefaultConstructionStepKind::AssignmentOptional => BorrowedConstruction::GroupedScalar {
            group_index: index,
            group: &groups[index],
            scalar_bindings: &bindings.group_scalar_bindings,
        },
        DefaultConstructionStepKind::ScalarFirstFit => {
            let binding = &bindings.scalar_slots[index];
            order = ScalarOrMixedSlotOrder::Scalar {
                scalar_index: 0,
                construction_slot_index: binding.construction_slot_index,
            };
            BorrowedConstruction::ScalarOrMixed {
                schedule: binding.schedule,
                scalar_slots: std::slice::from_ref(&binding.slot),
                list_slots: &[],
                slot_order: std::slice::from_ref(&order),
            }
        }
    };
    run(work)
}
