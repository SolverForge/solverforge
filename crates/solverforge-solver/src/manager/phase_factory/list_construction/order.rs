//! Frozen source ordering for list construction.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::SourceElement;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy};

/// Retry earlier blocked sources in order after each commit. Failed attempts
/// cannot extend the current pass. The all-admitted path allocates no queue.
pub(super) struct Pending<I> {
    fresh: I,
    blocked: std::collections::VecDeque<usize>,
    retries: usize,
}

impl<I: Iterator<Item = usize>> Pending<I> {
    pub(super) fn new(fresh: I) -> Self {
        Self {
            fresh,
            blocked: Default::default(),
            retries: 0,
        }
    }

    pub(super) fn next(&mut self) -> Option<usize> {
        if self.retries == 0 {
            return self.fresh.next();
        }
        self.retries -= 1;
        self.blocked.pop_front()
    }

    pub(super) fn defer(&mut self, source: usize) {
        self.blocked.push_back(source);
    }

    pub(super) fn committed(&mut self) {
        self.blocked.rotate_left(self.retries);
        self.retries = self.blocked.len();
    }
}

// Read model keys once, outside the comparator. A source index uniquely
// identifies a declaration, so the pair is a total order even on key ties.
pub(super) fn ordered_elements<'a, E: 'a>(
    entries: impl ExactSizeIterator<Item = SourceElement<'a, E>>,
    mut key: impl FnMut(&E) -> i64,
    mut stopped: impl FnMut() -> bool,
) -> Option<Vec<usize>> {
    let mut ranked = Vec::with_capacity(entries.len());
    for (index, entry) in entries.enumerate() {
        if index.is_multiple_of(GENERATION_POLL_INTERVAL) && stopped() {
            return None;
        }
        ranked.push((key(entry.element), entry.source_index));
    }
    if ranked.len() <= GENERATION_POLL_INTERVAL {
        if stopped() {
            return None;
        }
        ranked.sort_unstable();
        return (!stopped()).then(|| ranked.into_iter().map(|(_, entry)| entry).collect());
    }
    sort_observed(&mut ranked, Ord::cmp, &mut stopped)?;
    ranked
        .into_iter()
        .enumerate()
        .map(|(index, (_, source))| {
            (!index.is_multiple_of(GENERATION_POLL_INTERVAL) || !stopped()).then_some(source)
        })
        .collect()
}

pub(super) fn order_for_phase<'a, S, D, BestCb, E: 'a>(
    entries: impl ExactSizeIterator<Item = SourceElement<'a, E>>,
    phase_scope: &mut PhaseScope<'_, '_, S, D, BestCb>,
    control_policy: StepControlPolicy,
    key: impl Fn(&S, &E) -> i64,
) -> Option<Vec<usize>>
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

#[cfg(test)]
mod tests;
