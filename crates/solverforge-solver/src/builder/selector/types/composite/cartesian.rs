//! Cartesian discovery retains child coordinates, never owned subtrees.

use crate::stats::choice::{Cost, Ledger, Observe};
use smallvec::SmallVec;

// A Cartesian pair has one accounting identity. Its descendants inherit
// cancellation but never publish their own speculative learning events.
pub(super) struct Scan<'a, W> {
    pub(super) work: &'a mut W,
    pub(super) preview: bool,
    pub(super) cancelled: bool,
}
impl<W: Observe> Scan<'_, W> {
    pub(super) fn is_cancelled(&self) -> bool {
        W::CAN_STOP && self.cancelled
    }

    fn probe(&mut self) {
        if let Some(cost) = self.meter() {
            cost.probes += 1;
        }
    }

    pub(super) fn product(
        &mut self,
        node: usize,
        pull: impl FnOnce(&mut Self) -> Option<CandidateId>,
    ) -> Option<CandidateId> {
        let start = self.ledger().map(|w| w.meter);
        let outer = std::mem::replace(&mut self.preview, true);
        let result = pull(self);
        self.preview = outer;
        if let Some(w) = self.ledger() {
            w.attempt(node, 0, result.is_some(), false);
            w.charge(node, 0, start.unwrap());
        }
        result
    }
}

impl<W: Observe> Observe for Scan<'_, W> {
    const CAN_STOP: bool = W::CAN_STOP;

    fn stopped(&mut self) -> bool {
        if !W::CAN_STOP {
            return false;
        }
        self.cancelled = self.cancelled || self.work.stopped();
        self.cancelled
    }
    // Descendants can add physical work, but only the outer product can
    // publish an attempt. Ancestor unions observe the same meter delta.
    fn meter(&mut self) -> Option<&mut Cost> {
        self.work.meter()
    }

    fn ledger(&mut self) -> Option<&mut Ledger> {
        if self.preview {
            None
        } else {
            self.work.ledger()
        }
    }
}

use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::metadata::compose_sequential_tabu_signature;
use crate::heuristic::r#move::{Move, MoveTabuSignature};
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};

use super::state::{Handle, Pair, SelectorCompositionCursor};
use super::{CompositionNodeId, CompositionView, SequentialMoveCarrier, StatefulComposedFlat};

struct ActiveCartesianRow {
    left: Handle,
    leaf_signature: Option<MoveTabuSignature>,
    right_open: bool,
}
#[derive(Clone, Copy, Default)]
pub(super) struct CartesianSizes(usize);

// Product slab slots are recycled. Keep the monotone draw ID separate so
// a released ID cannot resolve to a later occupant of the same slot.
#[derive(Default)]
struct PairIndex {
    entries: Vec<(usize, usize)>,
    issued: usize,
    retired: usize,
}

impl PairIndex {
    const RELEASED: usize = usize::MAX;

    fn push(&mut self, handle: Handle) -> CandidateId {
        let Handle::Pair(slot) = handle else {
            unreachable!("product handle required")
        };
        if self.entries.len() == self.entries.capacity() && self.retired > self.entries.len() / 2 {
            self.entries.retain(|&(_, slot)| slot != Self::RELEASED);
            self.retired = 0;
        }
        let id = self.issued;
        self.issued += 1;
        self.entries.push((id, slot));
        CandidateId::new(id)
    }

    fn position(&self, id: CandidateId) -> Option<usize> {
        let key = id.index();
        // The freshly pulled window is contiguous even after compaction.
        let last = self.entries.last()?.0;
        let offset = last.checked_sub(key)?;
        let pos = self.entries.len() - 1;
        let i = if offset <= pos && self.entries[pos - offset].0 == key {
            pos - offset
        } else {
            self.entries
                .binary_search_by_key(&key, |entry| entry.0)
                .ok()?
        };
        (self.entries[i].1 != Self::RELEASED).then_some(i)
    }

    fn remove(&mut self, id: CandidateId) -> Option<Handle> {
        let i = self.position(id)?;
        let slot = self.entries[i].1;
        if i + 1 == self.entries.len() {
            self.entries.pop();
            while self
                .entries
                .last()
                .is_some_and(|entry| entry.1 == Self::RELEASED)
            {
                self.entries.pop();
                self.retired -= 1;
            }
        } else {
            self.entries[i].1 = Self::RELEASED;
            self.retired += 1;
        }
        Some(Handle::Pair(slot))
    }
}

pub(super) struct SelectorCompositionCartesianCursor {
    require_hard_improvement: bool,
    left: CompositionNodeId,
    right: CompositionNodeId,
    active_row: Option<ActiveCartesianRow>,
    pairs: PairIndex,
    context: MoveStreamContext,
}
impl SelectorCompositionCartesianCursor {
    pub(super) fn new(
        require_hard_improvement: bool,
        left: CompositionNodeId,
        right: CompositionNodeId,
        context: MoveStreamContext,
        sizes: CartesianSizes,
    ) -> Self {
        Self {
            require_hard_improvement,
            left,
            right,
            context,
            active_row: None,
            pairs: PairIndex {
                entries: Vec::with_capacity(sizes.0),
                ..Default::default()
            },
        }
    }
    pub(super) fn sizes(&self) -> CartesianSizes {
        CartesianSizes(self.pairs.entries.capacity())
    }
    pub(super) fn left(&self) -> CompositionNodeId {
        self.left
    }
    pub(super) fn right(&self) -> CompositionNodeId {
        self.right
    }
    pub(super) fn active_left(&self) -> Option<Handle> {
        self.active_row.as_ref().map(|r| r.left)
    }
    #[cfg(test)]
    pub(super) fn active_leaf_signature(&self) -> Option<&MoveTabuSignature> {
        self.active_row.as_ref()?.leaf_signature.as_ref()
    }
    pub(super) fn handle(&self, id: CandidateId) -> Option<Handle> {
        Some(Handle::Pair(self.pairs.entries[self.pairs.position(id)?].1))
    }
    pub(super) fn remove(&mut self, id: CandidateId) -> Option<Handle> {
        self.pairs.remove(id)
    }
    pub(super) fn next<
        'a,
        S: PlanningSolution,
        M: SequentialMoveCarrier<S>,
        Flat,
        FlatState,
        Resources,
        D,
    >(
        &mut self,
        arena: &mut SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>,
        director: &mut D,
        resources: &mut Resources,
        scan: &mut Scan<'_, impl Observe>,
    ) -> Option<CandidateId>
    where
        Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
        D: Director<S>,
    {
        loop {
            if scan.stopped() {
                return None;
            }
            if let Some(active) = self.active_row.as_mut() {
                let left = active.left;
                let Some(prefix) = arena.view(left) else {
                    arena.close_node(self.right);
                    arena.release_handle(left);
                    self.active_row = None;
                    continue;
                };
                let score_state = director.snapshot_score_state();
                let undo = prefix.do_move(director);
                drop(prefix);
                let inspected = (|| {
                    if scan.stopped() {
                        return None;
                    }
                    if !active.right_open {
                        if let Some(cost) = scan.meter() {
                            cost.opens += 1;
                        }
                        arena.open_node(self.right, resources, director, self.context.preview());
                        active.right_open = true;
                    }
                    loop {
                        if scan.stopped() {
                            return None;
                        }
                        scan.probe();
                        let Some(id) = arena.pull_at(self.right, director, resources, scan) else {
                            break None;
                        };
                        let metadata = {
                            let Some(right) = arena.candidate_at(self.right, id) else {
                                arena.release_at(self.right, id);
                                continue;
                            };
                            scan.probe();
                            if !right.is_doable_with_working_preview(director) {
                                None
                            } else {
                                let parts: (&[usize], &[usize]) = match &right {
                                    CompositionView::Borrowed(mov) => mov.entity_parts(),
                                    CompositionView::Sequential(pair) => {
                                        (pair.entity_indices(), &[])
                                    }
                                };
                                Some((
                                    arena.with_parts(left, |lhs| {
                                        combined_entity_indices(lhs, parts)
                                    }),
                                    self.context.requires_move_signatures().then(|| {
                                        let left_signature = arena
                                            .prefix_signature(left, active.leaf_signature.as_ref())
                                            .expect("live prefix must have a preview signature");
                                        compose_sequential_tabu_signature(
                                            "cartesian_product",
                                            left_signature,
                                            &right.tabu_signature(director),
                                        )
                                    }),
                                ))
                            }
                        };
                        if let Some(metadata) = metadata {
                            break Some((arena.retain_at(self.right, id), metadata));
                        }
                        assert!(arena.release_at(self.right, id));
                    }
                })();
                arena.view(left).unwrap().undo_move(director, undo);
                director.restore_score_state(score_state);
                // One applied prefix per inspection, even on exhaustion or
                // interruption. Skipped right candidates share that preview.
                if let Some(cost) = scan.meter() {
                    cost.endpoints += arena.with_parts(left, |(a, b)| (a.len() + b.len()) as u128);
                    cost.undos += 1;
                }
                if let Some((right, (entity_indices, tabu_signature))) = inspected {
                    let handle = arena.pair(Pair {
                        left,
                        right,
                        entity_indices,
                        tabu_signature,
                        hard: self.require_hard_improvement,
                    });
                    return Some(self.pairs.push(handle));
                }
                self.active_row = None;
                arena.close_node(self.right);
                arena.release_handle(left);
            }
            if scan.stopped() {
                return None;
            }
            scan.probe();
            let left_id = arena.pull_at(self.left, director, resources, scan)?;
            let (left_is_doable, leaf_signature) = {
                // Taking a winner can consume a sample with another draw scheduled.
                let Some(left) = arena.candidate_at(self.left, left_id) else {
                    arena.release_at(self.left, left_id);
                    continue;
                };
                scan.probe();
                let doable = left.is_doable_with_working_preview(director);
                // Nested products already retain their preview identity. Only
                // a leaf needs a signature computed against this director.
                let signature = (doable
                    && self.context.requires_move_signatures()
                    && matches!(left, CompositionView::Borrowed(_)))
                .then(|| left.tabu_signature(director).into_owned());
                (doable, signature)
            };
            if !left_is_doable {
                assert!(arena.release_at(self.left, left_id));
                continue;
            }
            let left = arena.retain_at(self.left, left_id);
            self.active_row = Some(ActiveCartesianRow {
                left,
                leaf_signature,
                right_open: false,
            });
        }
    }
}
pub(super) fn combined_entity_indices(
    left: (&[usize], &[usize]),
    right: (&[usize], &[usize]),
) -> SmallVec<[usize; 8]> {
    let mut entity_indices = SmallVec::<[usize; 8]>::new();
    for &entity_index in left.0.iter().chain(left.1).chain(right.0).chain(right.1) {
        if !entity_indices.contains(&entity_index) {
            entity_indices.push(entity_index);
        }
    }
    entity_indices
}

#[cfg(test)]
mod retention;
