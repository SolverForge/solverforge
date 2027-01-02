use super::{
    AssignedValueSequenceIndex, AssignmentFamilyCursor, CompoundScalarMove, PlanningSolution,
    ScalarAssignmentBinding, ScalarAssignmentMoveCursor, ScalarAssignmentState,
};
use crate::stats::choice::Observe;

// A stop poll is not work. Charge at the domain access instead, including
// misses, and forward charges even between amortized cancellation polls.
pub(in super::super) trait Discovery {
    fn poll(&mut self) -> bool;
    fn probes(&mut self) -> Probes<'_>;

    fn probe(&mut self) {
        self.probes().probe();
    }
}

// Validation needs the current counter, not a specialization for every
// scan and cancellation callback that can reach the same edit overlay.
#[derive(Default)]
pub(in super::super) struct Probes<'a>(Option<&'a mut u128>);

impl Probes<'_> {
    fn probe(&mut self) {
        if let Some(count) = &mut self.0 {
            **count += 1;
        }
    }

    pub(in super::super) fn legal<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        row: usize,
        value: Option<usize>,
    ) -> bool {
        self.probe();
        group.value_is_legal(solution, row, value)
    }
    pub(in super::super) fn edge_allowed<S>(
        &mut self,
        group: &ScalarAssignmentBinding<S>,
        solution: &S,
        left: usize,
        left_value: usize,
        right: usize,
        right_value: usize,
    ) -> bool {
        self.probe();
        group.assignment_edge_allowed(solution, left, left_value, right, right_value)
    }
}

impl Discovery for Probes<'_> {
    fn poll(&mut self) -> bool {
        false
    }

    fn probes(&mut self) -> Probes<'_> {
        Probes(self.0.as_deref_mut())
    }
}

impl<F: FnMut() -> bool> Discovery for F {
    fn poll(&mut self) -> bool {
        self()
    }
    fn probes(&mut self) -> Probes<'_> {
        Probes::default()
    }
}

pub(super) struct Observed<'a, F, W>(pub(super) &'a mut F, pub(super) &'a mut W);

impl<F: FnMut() -> bool, W: Observe> Discovery for Observed<'_, F, W> {
    fn poll(&mut self) -> bool {
        (self.0)() || self.1.stopped()
    }
    fn probes(&mut self) -> Probes<'_> {
        Probes(self.1.meter().map(|cost| &mut cost.probes))
    }
}

pub(in super::super) struct Scan<'a, D, const INTERVAL: usize> {
    pub(in super::super) control: &'a mut D,
    scanned: usize,
    pub(in super::super) cancelled: bool,
}

impl<'a, D, const INTERVAL: usize> Scan<'a, D, INTERVAL> {
    pub(in super::super) fn new(control: &'a mut D) -> Self {
        Self {
            control,
            scanned: 0,
            cancelled: false,
        }
    }
}

impl<D: Discovery, const INTERVAL: usize> Discovery for Scan<'_, D, INTERVAL> {
    fn poll(&mut self) -> bool {
        self.scanned = self.scanned.wrapping_add(1);
        self.cancelled =
            self.cancelled || (self.scanned.is_multiple_of(INTERVAL) && self.control.poll());
        self.cancelled
    }
    fn probes(&mut self) -> Probes<'_> {
        self.control.probes()
    }
}

pub(super) fn next_family_move<'a, const PLACEMENT: bool, S, ShouldStop>(
    cursor: &mut AssignmentFamilyCursor,
    index: Option<&AssignedValueSequenceIndex>,
    group: &'a ScalarAssignmentBinding<S>,
    solution: &S,
    state: &mut ScalarAssignmentState,
    should_stop: &mut ShouldStop,
) -> Option<CompoundScalarMove<'a, S>>
where
    S: PlanningSolution,
    ShouldStop: Discovery,
{
    if should_stop.poll() {
        return None;
    }
    // Dispatch already polled on entry. Amortize further control reads over
    // rejected coordinates, but keep per-edit checks inside repair searches.
    let mut stop_scan =
        Scan::<_, { crate::phase::control::GENERATION_POLL_INTERVAL }>::new(should_stop);
    let index = || index.expect("value-family open must initialize the index");
    let candidate = match cursor {
        AssignmentFamilyCursor::EntityValues(c) => {
            c.next(group, solution, state, &mut Vec::new(), should_stop)
        }
        _ if PLACEMENT => unreachable!("placement opened a non-entity cursor"),
        AssignmentFamilyCursor::Capacity(c) => {
            c.next(group, solution, state, &mut Vec::new(), should_stop)
        }
        AssignmentFamilyCursor::OptionalAdjustment(c) => {
            c.next(group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::PairWindow(c) => c.next(group, solution, state, &mut stop_scan),
        AssignmentFamilyCursor::CycleWindow(c) => c.next(group, solution, state, &mut stop_scan),
        AssignmentFamilyCursor::ValueWindow(c) => {
            c.next(index(), group, solution, state, &mut stop_scan)
        }
        AssignmentFamilyCursor::Interval(c) => c.next(index(), group, solution, state, should_stop),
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
    if candidate.is_none() && !should_stop.poll() {
        std::mem::replace(cursor, AssignmentFamilyCursor::Empty).recycle(state);
    }
    candidate
}

impl<S: PlanningSolution, const PLACEMENT: bool> ScalarAssignmentMoveCursor<'_, S, PLACEMENT> {
    /// Return the maintained base and rotated buffers to the solve-owned pool.
    pub(crate) fn into_state(mut self) -> ScalarAssignmentState {
        if !PLACEMENT {
            for slot in self.family_slots {
                slot.cursor.recycle(&mut self.state);
            }
        }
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

        // A pinned proposal is neither a duplicate nor family exhaustion.
        // Continue the same turn before assigning an identity or spending a yield.
        let candidate = loop {
            let cursor = &mut self.family_slots[slot_index].cursor;
            let index = self.index_cache.as_ref();
            let Some(candidate) = next_family_move::<PLACEMENT, _, _>(
                cursor,
                index,
                group,
                solution,
                &mut self.state,
                &mut Observed(should_stop, work),
            ) else {
                break None;
            };
            if S::HAS_PINNED_ENTITIES
                && candidate
                    .edits()
                    .iter()
                    .any(|edit| solution.is_entity_pinned(edit.descriptor_index, edit.entity_index))
            {
                continue;
            }
            break Some(candidate);
        };
        if candidate.is_none() && !should_stop() && !work.stopped() {
            self.family_slots[slot_index].exhausted = true;
        }
        candidate
    }
}
