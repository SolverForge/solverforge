use super::*;

pub(super) fn next_family_move<'a, const PLACEMENT: bool, S, ShouldStop>(
    cursor: &mut AssignmentFamilyCursor,
    index: Option<&AssignedValueSequenceIndex>,
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    edits: &mut Vec<ScalarEdit<S>>,
    should_stop: &mut ShouldStop,
) -> Option<CompoundScalarMove<'a, S>>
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
        AssignmentFamilyCursor::Interval(c) => {
            c.next(index(), group, solution, state, edits, should_stop)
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
    /// Return the maintained base and rotated buffers to the solve-owned pool.
    pub(crate) fn into_state(mut self) -> ScalarAssignmentState {
        self.state.finish_step(self.index_cache);
        self.state
    }

    /// All opens in one step share the same rotated view of committed membership.
    pub(super) fn value_index(
        &mut self,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<&AssignedValueSequenceIndex> {
        if self.index_cache.is_none() {
            self.index_cache =
                AssignedValueSequenceIndex::build(&mut self.state, self.options, should_stop, work);
        }
        self.index_cache.as_ref()
    }

    pub(super) fn next_slot_move<'a>(
        &mut self,
        group: &'a ScalarAssignmentBinding<S>,
        solution: &S,
        slot_index: usize,
        should_stop: &mut impl FnMut() -> bool,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CompoundScalarMove<'a, S>> {
        if matches!(
            self.family_slots[slot_index].cursor,
            AssignmentFamilyCursor::Empty
        ) {
            let family = self.family_slots[slot_index].family;
            if let Some(cost) = work.meter() {
                cost.opens += 1;
            }
            let cursor =
                self.open_family_cursor(group, solution, family, self.options, should_stop, work)?;
            self.family_slots[slot_index].cursor = cursor;
            if matches!(
                self.family_slots[slot_index].cursor,
                AssignmentFamilyCursor::Empty
            ) {
                self.family_slots[slot_index].exhausted = true;
                return None;
            }
        }

        let candidate = {
            let cursor = &mut self.family_slots[slot_index].cursor;
            let index = self.index_cache.as_ref();
            next_family_move::<PLACEMENT, _, _>(
                cursor,
                index,
                group,
                solution,
                &mut self.state,
                &mut self.edit_scratch,
                &mut || should_stop() || work.stopped(),
            )
        };
        if candidate.is_none() && !should_stop() && !work.stopped() {
            self.family_slots[slot_index].exhausted = true;
        }
        candidate
    }
}
