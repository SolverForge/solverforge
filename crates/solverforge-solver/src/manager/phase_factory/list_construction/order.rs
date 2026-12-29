//! Frozen source ordering for list construction.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::SourceElement;
use crate::phase::control::GENERATION_POLL_INTERVAL;
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy};

// Read model keys once, outside the comparator. A source index uniquely
// identifies a declaration, so the pair is a total order even on key ties.
pub(super) fn ordered_elements<'a, E: 'a>(
    entries: impl ExactSizeIterator<Item = SourceElement<'a, E>>,
    mut key: impl FnMut(&E) -> i64,
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<SourceElement<'a, E>>> {
    let mut ranked = Vec::with_capacity(entries.len());
    for (index, entry) in entries.enumerate() {
        if index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        ranked.push((key(entry.element), entry));
    }
    if stopped() {
        return None;
    }
    ranked.sort_unstable_by_key(|(key, entry)| (*key, entry.source_index));
    (!stopped()).then(|| ranked.into_iter().map(|(_, entry)| entry).collect())
}

pub(super) fn order_for_phase<'a, S, D, BestCb, E: 'a>(
    entries: impl ExactSizeIterator<Item = SourceElement<'a, E>>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    control_policy: StepControlPolicy,
    key: impl Fn(&S, &E) -> i64,
) -> Option<Vec<SourceElement<'a, E>>>
where
    S: PlanningSolution,
    D: Director<S>,
    BestCb: ProgressCallback<S>,
{
    let ordered = ordered_elements(
        entries,
        |element| key(phase_scope.score_director().working_solution(), element),
        || phase_scope.solver_scope().work_should_stop(),
    );
    if ordered.is_none() {
        // Settle the read-only stop observation before ending the phase.
        control_policy.should_terminate_construction(phase_scope.solver_scope_mut());
        phase_scope.update_best_solution();
    }
    ordered
}
