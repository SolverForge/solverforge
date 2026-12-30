//! Stream rows of list-shadowed elements.
//!
//! An owner's list shadow update rewrites fields of the elements it holds, so
//! those writes are mutations the constraint streams must see. Every element row
//! is retracted while it still holds the shadows it was inserted with, and
//! inserted again once its shadows are final:
//!
//! - before an owner's list changes, the rows of the elements it holds are
//!   retracted and marked pending;
//! - after the change, the rows of elements that arrived from no list are
//!   retracted, the shadows are rewritten, and every element the owner now
//!   holds is inserted;
//! - an element that left this owner and is still pending is held by no list
//!   yet: its shadows are cleared and its row inserted. If another owner picks it
//!   up afterwards, that owner retracts the cleared row like any arrival.
//!
//! Pending marks are reused across moves, so tracking allocates only while the
//! element count grows.
//!
//! A solution with a cascading shadow (`PlanningSolution::HAS_CASCADING_SHADOWS`)
//! rescores only the elements whose shadows change, and defers their rows to
//! the end of the move. Its element rows read nothing but the list structure
//! (owner, previous, next and, when declared, index) and the cascading value,
//! so an element keeps its row while those stay equal:
//!
//! - before an owner's list changes, the elements it holds are recorded, and
//!   no row is retracted;
//! - after the change, an element whose structure shadows differ from its new
//!   place (`PlanningSolution::list_structure_unchanged`, read before the
//!   structure is rewritten), including an arrival from no list, is retracted
//!   while it still holds its old shadows, then the structure is rewritten;
//! - once every owner the move notified has been refreshed, an element that
//!   was held and is now in no list is retracted and cleared, the cascading
//!   values are propagated from the retracted elements, each element whose
//!   value changes is retracted before its write, and every retracted
//!   element is inserted exactly once.
//!
//! Solutions without a cascading shadow never reach that code: the branch is
//! on an associated constant.

use solverforge_core::domain::{CascadePropagation, PlanningSolution};
use solverforge_core::score::Score;

use super::weight_mode::RowDeltas;

#[derive(Clone, Copy)]
struct PendingElement {
    element: usize,
    source: usize,
    owner_descriptor: usize,
    owner_index: usize,
}

#[derive(Default)]
pub(super) struct ListShadowRows {
    pending: Vec<PendingElement>,
    is_pending: Vec<bool>,
    // Present only for solutions with a cascading shadow, from their first
    // notified change; boxed so other solutions pay one pointer.
    cascade: Option<Box<CascadeRows>>,
}

struct CascadeRows {
    propagation: CascadePropagation,
    // Owner notifications of the current move still waiting for their
    // `after` half.
    open_changes: usize,
    // The change source of element rows.
    source: usize,
    // Membership is final only after the last notification for each owner.
    held: Vec<bool>,
    overlapping: bool,
    refreshed: Vec<(usize, usize)>,
    // Elements the notified owners held before the move.
    recorded: Vec<usize>,
    // The elements propagation starts from, reused across moves.
    seeds: Vec<usize>,
    // One source per structural seed; downstream changes use the cascade source.
    seed_sources: Vec<usize>,
}

impl ListShadowRows {
    pub(super) fn clear(&mut self) {
        self.pending.clear();
        self.is_pending.fill(false);
        // The dependency index is rebuilt from the next solution.
        self.cascade = None;
    }

    fn mark(&mut self, element: usize, pending: bool) {
        if element >= self.is_pending.len() {
            self.is_pending.resize(element + 1, false);
        }
        self.is_pending[element] = pending;
    }

    fn pending(&self, element: usize) -> bool {
        self.is_pending.get(element).copied().unwrap_or(false)
    }

    pub(super) fn retract_held<S, C>(
        &mut self,
        solution: &S,
        constraints: &mut C,
        owner_descriptor: usize,
        owner_index: usize,
    ) -> S::Score
    where
        S: PlanningSolution,
        C: RowDeltas<S, S::Score>,
    {
        let mut delta = S::Score::zero();
        let Some((source, elements)) = solution.list_shadow_elements(owner_descriptor, owner_index)
        else {
            return delta;
        };
        for &element in elements {
            if self.pending(element) {
                continue;
            }
            delta = delta + constraints.retract_row(solution, element, source);
            self.mark(element, true);
            self.pending.push(PendingElement {
                element,
                source,
                owner_descriptor,
                owner_index,
            });
        }
        delta
    }

    /// Rewrites the owner's shadows between retracting its arrivals and
    /// inserting everything it holds, and inserts the owner's own row too, so
    /// the owner observes its refreshed aggregates.
    pub(super) fn refresh_owner<S, C>(
        &mut self,
        solution: &mut S,
        constraints: &mut C,
        owner_descriptor: usize,
        owner_index: usize,
        splices: &[crate::ListSplice],
    ) -> S::Score
    where
        S: PlanningSolution,
        C: RowDeltas<S, S::Score>,
    {
        let mut delta = S::Score::zero();
        if let Some((source, elements)) =
            solution.list_shadow_elements(owner_descriptor, owner_index)
        {
            for &element in elements {
                if !self.pending(element) {
                    delta = delta + constraints.retract_row(solution, element, source);
                }
            }
        }
        solution.update_entity_shadows(owner_descriptor, owner_index);
        delta = delta + constraints.insert_owner(solution, owner_index, owner_descriptor, splices);
        if let Some((source, elements)) =
            solution.list_shadow_elements(owner_descriptor, owner_index)
        {
            for &element in elements {
                delta = delta + constraints.insert_row(solution, element, source);
                self.mark(element, false);
            }
        }
        let mut position = 0;
        while position < self.pending.len() {
            let entry = self.pending[position];
            if entry.owner_descriptor != owner_descriptor || entry.owner_index != owner_index {
                position += 1;
                continue;
            }
            self.pending.swap_remove(position);
            if self.pending(entry.element) {
                solution.clear_list_shadows(entry.element);
                delta = delta + constraints.insert_row(solution, entry.element, entry.source);
                self.mark(entry.element, false);
            }
        }
        delta
    }

    /// Opens one owner notification of a cascading move and records the
    /// elements the owner holds before it changes. No row is retracted yet:
    /// only the elements whose structure the change rewrites are.
    pub(super) fn begin_cascading_change<S: PlanningSolution>(
        &mut self,
        solution: &S,
        owner_descriptor: usize,
        owner_index: usize,
    ) {
        let cascade = self.cascade.get_or_insert_with(|| {
            let count = solution.cascading_element_count();
            Box::new(CascadeRows {
                propagation: CascadePropagation::new(solution),
                open_changes: 0,
                source: 0,
                held: vec![false; count],
                overlapping: false,
                refreshed: Vec::new(),
                recorded: Vec::new(),
                seeds: Vec::new(),
                seed_sources: Vec::new(),
            })
        });
        cascade.open_changes += 1;
        let Some((source, elements)) = solution.list_shadow_elements(owner_descriptor, owner_index)
        else {
            return;
        };
        cascade.source = source;
        if let Some(i) = cascade
            .refreshed
            .iter()
            .position(|&owner| owner == (owner_descriptor, owner_index))
        {
            // A second splice supersedes the first while another owner is open.
            // Pending rows still need their original retraction, but their order
            // is no longer the final list order.
            cascade.refreshed.swap_remove(i);
            cascade.overlapping = true;
            for &element in elements {
                cascade.held[element] = false;
            }
        }
        cascade.recorded.extend_from_slice(elements);
    }

    /// Retracts the rows of the owner's elements whose structure changes
    /// (moved, re-linked, or arrived from no list), refreshes the owner's
    /// list structure for a cascading move and inserts the owner's row;
    /// element rows stay retracted until the move's last owner is refreshed,
    /// when the cascading values are propagated and every pending element is
    /// inserted once.
    pub(super) fn refresh_cascading_owner<S, C>(
        &mut self,
        solution: &mut S,
        constraints: &mut C,
        owner_descriptor: usize,
        owner_index: usize,
        splices: &[crate::ListSplice],
    ) -> S::Score
    where
        S: PlanningSolution,
        C: RowDeltas<S, S::Score>,
    {
        let mut delta = S::Score::zero();
        if let Some((source, elements)) =
            solution.list_shadow_elements(owner_descriptor, owner_index)
        {
            let cascade = self
                .cascade
                .as_mut()
                .expect("a cascading change was opened");
            cascade.source = source;
            cascade.refreshed.push((owner_descriptor, owner_index));
            for (index, &element) in elements.iter().enumerate() {
                cascade.overlapping |= cascade.held[element];
                cascade.held[element] = true;
                if self.is_pending.get(element).copied().unwrap_or(false)
                    || solution.list_structure_unchanged(
                        element,
                        owner_descriptor,
                        owner_index,
                        index,
                        index.checked_sub(1).map(|previous| elements[previous]),
                        elements.get(index + 1).copied(),
                    )
                {
                    continue;
                }
                // The structure is rewritten below: an element that is not
                // pending still holds the structure its row was inserted with.
                delta = delta + constraints.retract_row(solution, element, source);
                if element >= self.is_pending.len() {
                    self.is_pending.resize(element + 1, false);
                }
                self.is_pending[element] = true;
                cascade.seeds.push(element);
                cascade.seed_sources.push(source);
            }
        }
        solution.update_list_structure_shadows(owner_descriptor, owner_index);
        delta = delta + constraints.insert_owner(solution, owner_index, owner_descriptor, splices);
        let cascade = self
            .cascade
            .as_mut()
            .expect("a cascading change was opened");
        cascade.open_changes -= 1;
        if cascade.open_changes == 0 {
            delta = delta + self.finish_cascading_move(solution, constraints);
        }
        delta
    }

    fn finish_cascading_move<S, C>(&mut self, solution: &mut S, constraints: &mut C) -> S::Score
    where
        S: PlanningSolution,
        C: RowDeltas<S, S::Score>,
    {
        let mut delta = S::Score::zero();
        let cascade = self
            .cascade
            .as_mut()
            .expect("a cascading change was opened");
        let CascadeRows {
            propagation,
            source,
            held,
            refreshed,
            overlapping,
            recorded,
            seeds,
            seed_sources,
            ..
        } = &mut **cascade;
        let source = *source;
        if *overlapping {
            // A transfer can have appeared in two intermediate lists. Restore
            // membership of the destination even if the source reopened last.
            for &(descriptor, owner) in refreshed.iter() {
                if let Some((_, elements)) = solution.list_shadow_elements(descriptor, owner) {
                    for &element in elements {
                        held[element] = true;
                    }
                }
            }
        }
        // Elements that left their owner and joined no refreshed owner are in
        // no list: their rows still hold their old structure.
        for &element in recorded.iter() {
            if !held[element] && !self.is_pending.get(element).copied().unwrap_or(false) {
                delta = delta + constraints.retract_row(solution, element, source);
                if element >= self.is_pending.len() {
                    self.is_pending.resize(element + 1, false);
                }
                self.is_pending[element] = true;
                seeds.push(element);
                seed_sources.push(source);
            }
        }
        recorded.clear();
        for &element in seeds.iter() {
            if !held[element] {
                solution.clear_list_shadows(element);
            }
        }
        // Pre-move membership is no longer needed. Reuse its buffer for
        // downstream changes while propagation borrows the structural seeds.
        let downstream = recorded;
        let is_pending = &mut self.is_pending;
        let retract = |solution: &S, element: usize| {
            if !is_pending.get(element).copied().unwrap_or(false) {
                delta = delta + constraints.retract_row(solution, element, source);
                if element >= is_pending.len() {
                    is_pending.resize(element + 1, false);
                }
                is_pending[element] = true;
                downstream.push(element);
            }
        };
        if std::mem::take(overlapping) {
            propagation.propagate(solution, seeds.iter().copied(), retract);
        } else {
            // Refresh appended changed elements in final order, one owner at
            // a time. The unheld rows were appended last, after all owners.
            propagation.propagate_in_list_order(solution, seeds, retract);
        }
        for (element, row_source) in seeds
            .drain(..)
            .zip(seed_sources.drain(..))
            .chain(downstream.drain(..).map(|element| (element, source)))
        {
            delta = delta + constraints.insert_row(solution, element, row_source);
            self.is_pending[element] = false;
        }
        for (descriptor, owner) in refreshed.drain(..) {
            if let Some((_, elements)) = solution.list_shadow_elements(descriptor, owner) {
                for &element in elements {
                    held[element] = false;
                }
            }
        }
        delta
    }
}
