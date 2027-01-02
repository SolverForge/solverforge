//! Frozen source ordering for list construction.

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::builder::context::SourceElement;
use crate::phase::control::{sort_observed, GENERATION_POLL_INTERVAL};
use crate::scope::{PhaseScope, ProgressCallback, StepControlPolicy};

const END: usize = usize::MAX;

struct Blocked {
    source: usize,
    next: usize,
}

/// Retry earlier blocked sources in order after each commit. The cursor
/// separates failures in this pass from untried sources in one linked chain.
/// The all-admitted path allocates no slots.
pub(super) struct Pending<I> {
    fresh: I,
    blocked: Vec<Blocked>,
    head: usize,
    previous: usize,
    free: usize,
}

impl<I: Iterator<Item = usize>> Pending<I> {
    pub(super) fn new(fresh: I) -> Self {
        Self {
            fresh,
            blocked: Vec::new(),
            head: END,
            previous: END,
            free: END,
        }
    }

    fn cursor(&mut self) -> &mut usize {
        if self.previous == END {
            &mut self.head
        } else {
            &mut self.blocked[self.previous].next
        }
    }

    pub(super) fn next(&mut self) -> Option<usize> {
        let slot = *self.cursor();
        if slot == END {
            return self.fresh.next();
        }
        *self.cursor() = self.blocked[slot].next;
        self.blocked[slot].next = self.free;
        self.free = slot;
        Some(self.blocked[slot].source)
    }

    pub(super) fn defer(&mut self, source: usize) {
        // Reinsert a failed retry before the untouched suffix, or append a
        // fresh failure at the end. Neither is eligible until the next commit.
        let next = *self.cursor();
        let slot = if self.free == END {
            self.blocked.push(Blocked { source, next });
            self.blocked.len() - 1
        } else {
            let slot = self.free;
            self.free = self.blocked[slot].next;
            self.blocked[slot] = Blocked { source, next };
            slot
        };
        *self.cursor() = slot;
        self.previous = slot;
    }

    pub(super) fn committed(&mut self) {
        self.previous = END;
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
