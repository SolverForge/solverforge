//! Canonical compiled source-indexed regret insertion.

use std::fmt;

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::{
    ListConstructionKernelError, RuntimeListElement, RuntimeListSlot, RuntimeListSourceIndex,
};
use crate::heuristic::selector::nearby_list_change::CrossEntityDistanceMeter;
use crate::list_groups::JointBounds;
use crate::manager::{run_regret, run_regret_grouped};
use crate::scope::{ProgressCallback, SolverScope, StepControlPolicy};

/// Executes canonical regret insertion against a borrowed prepared source
/// binding and the executor's validated current source work.
pub(crate) fn execute_runtime_list_regret_insertion<S, V, DM, IDM, D, ProgressCb>(
    slot: &RuntimeListSlot<'_, S, V, DM, IDM>,
    source_index: &mut RuntimeListSourceIndex<RuntimeListElement<V>>,
    unassigned: &[usize],
    bounds: JointBounds,
    control_policy: StepControlPolicy,
    solver_scope: &mut SolverScope<'_, S, D, ProgressCb>,
) -> Result<(), ListConstructionKernelError>
where
    S: PlanningSolution + Clone + Send + Sync + 'static,
    V: Clone + PartialEq + Send + Sync + fmt::Debug + 'static,
    DM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    IDM: Clone + Send + Sync + fmt::Debug + CrossEntityDistanceMeter<S>,
    D: Director<S>,
    ProgressCb: ProgressCallback<S>,
{
    let solution = solver_scope.working_solution();
    if let Some(groups) = slot.bound_element_groups(solution, source_index) {
        let Some(placement) = super::access::group_placement(slot, &groups, solver_scope) else {
            control_policy.should_terminate_construction(solver_scope);
            return Ok(());
        };
        run_regret_grouped(
            slot,
            source_index,
            unassigned,
            &groups,
            &placement,
            bounds,
            control_policy,
            solver_scope,
        );
        return Ok(());
    }
    run_regret(slot, source_index, unassigned, control_policy, solver_scope);
    Ok(())
}
