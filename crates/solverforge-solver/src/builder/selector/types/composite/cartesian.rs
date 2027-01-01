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
use crate::heuristic::selector::move_selector::{CandidateId, MoveCandidateRef, MoveStreamContext};

use super::state::{Handle, Pair, SelectorCompositionCursor};
use super::{CompositionNodeId, SequentialMoveCarrier, StatefulComposedFlat};

struct ActiveCartesianRow {
    left: Handle,
    left_signature: Option<MoveTabuSignature>,
    right_open: bool,
}
#[derive(Clone, Copy, Default)]
pub(super) struct CartesianSizes(usize);

pub(super) struct SelectorCompositionCartesianCursor {
    require_hard_improvement: bool,
    left: CompositionNodeId,
    right: CompositionNodeId,
    active_row: Option<ActiveCartesianRow>,
    pairs: Vec<Option<Handle>>,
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
            pairs: Vec::with_capacity(sizes.0),
        }
    }
    pub(super) fn sizes(&self) -> CartesianSizes {
        CartesianSizes(self.pairs.len())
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
    pub(super) fn handle(&self, id: CandidateId) -> Option<Handle> {
        *self.pairs.get(id.index())?
    }
    pub(super) fn remove(&mut self, id: CandidateId) -> Option<Handle> {
        self.pairs.get_mut(id.index())?.take()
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
                                    MoveCandidateRef::Borrowed(mov) => mov.entity_parts(),
                                    MoveCandidateRef::Sequential(pair) => {
                                        (pair.entity_indices(), &[])
                                    }
                                };
                                Some((
                                    combined_entity_indices(arena.entity_parts(left), parts),
                                    active.left_signature.as_ref().map(|left_signature| {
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
                    let (primary, secondary) = arena.entity_parts(left);
                    cost.endpoints += (primary.len() + secondary.len()) as u128;
                    cost.undos += 1;
                }
                if let Some((right, (entity_indices, tabu_signature))) = inspected {
                    let pair_id = CandidateId::new(self.pairs.len());
                    let handle = arena.pair(Pair {
                        left,
                        right,
                        entity_indices,
                        tabu_signature,
                        hard: self.require_hard_improvement,
                    });
                    self.pairs.push(Some(handle));
                    return Some(pair_id);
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
            let (left_is_doable, left_signature) = {
                // Taking a winner can consume a sample with another draw scheduled.
                let Some(left) = arena.candidate_at(self.left, left_id) else {
                    arena.release_at(self.left, left_id);
                    continue;
                };
                scan.probe();
                let doable = left.is_doable_with_working_preview(director);
                let signature = (doable && self.context.requires_move_signatures())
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
                left_signature,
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
