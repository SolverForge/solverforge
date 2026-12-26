use super::*;

pub(super) fn next_family_move<const PLACEMENT: bool, S, ShouldStop>(
    cursor: &mut AssignmentFamilyCursor,
    index: Option<&AssignedValueSequenceIndex>,
    group: &ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    edits: &mut Vec<ScalarEdit<S>>,
    should_stop: &mut ShouldStop,
) -> Option<CompoundScalarMove<S>>
where
    S: PlanningSolution,
    ShouldStop: FnMut() -> bool,
{
    if should_stop() {
        return None;
    }
    // Dispatch already polled on entry. Amortize further control reads over
    // rejected coordinates, but keep per-edit checks inside repair searches.
    let mut scanned = 0usize;
    let mut cancelled = false;
    let mut stop_scan = || {
        scanned = scanned.wrapping_add(1);
        cancelled |= scanned.is_multiple_of(crate::phase::control::GENERATION_POLL_INTERVAL)
            && should_stop();
        cancelled
    };
    let index = || index.expect("value-family open must initialize the index");
    let candidate = match cursor {
        AssignmentFamilyCursor::EntityValues(c) => {
            c.next(group, solution, state, edits, should_stop)
        }
        _ if PLACEMENT => unreachable!("placement opened a non-entity cursor"),
        AssignmentFamilyCursor::Capacity(c) => c.next(group, solution, state, edits, should_stop),
        AssignmentFamilyCursor::OptionalAdjustment(c) => {
            c.next(group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::PairWindow(c) => c.next(group, solution, state, &mut stop_scan),
        AssignmentFamilyCursor::CycleWindow(c) => c.next(group, solution, state, &mut stop_scan),
        AssignmentFamilyCursor::ValueWindow(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::ValueLongWindow(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::ValueRunGapSwap(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::ValueRunRelease(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::ValueWindowCycle(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::ValueBlockReassignment(c) => {
            c.next(index(), group, solution, state, should_stop)
        }
        AssignmentFamilyCursor::Empty => None,
    };
    if candidate.is_none() && !should_stop() {
        *cursor = AssignmentFamilyCursor::Empty;
    }
    candidate
}

impl<S: PlanningSolution, const PLACEMENT: bool> ScalarAssignmentMoveCursor<S, PLACEMENT> {
    /// Builds the assigned value/sequence index once per step. Family opens
    /// and pulls borrow it; no family cursor owns a copy any more. Builds
    /// are pure reads of the committed solution/state (every candidate
    /// build rolls back), so the content is identical across opens within
    /// a step.
    pub(super) fn value_index(
        &mut self,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<&AssignedValueSequenceIndex> {
        if self.index_cache.is_none() {
            self.index_cache =
                AssignedValueSequenceIndex::build(&self.state, self.options, should_stop, work);
        }
        self.index_cache.as_ref()
    }
}
