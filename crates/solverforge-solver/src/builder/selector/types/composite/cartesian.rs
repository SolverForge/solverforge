//! Indexed owned-pair Cartesian cursor.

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
    fn stopped(&mut self) -> bool {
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
use crate::heuristic::r#move::{
    Move, MoveTabuSignature, SequentialCompositeMove, SequentialCompositeMoveRef,
};
use crate::heuristic::selector::move_selector::{
    CandidateId, CandidateStore, MoveCandidateRef, MoveStreamContext,
};

use super::state::SelectorCompositionCursor;
use super::{CompositionNodeId, SequentialMoveCarrier, StatefulComposedFlat};

struct CartesianRow<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    left: M,
    right_moves: CandidateStore<S, M>,
    live_pairs: usize,
}

struct ActiveCartesianRow {
    row_index: usize,
    left_signature: Option<MoveTabuSignature>,
    right_open: bool,
}

struct CartesianPair {
    row_index: usize,
    right_id: CandidateId,
    entity_indices: SmallVec<[usize; 8]>,
    tabu_signature: Option<MoveTabuSignature>,
}

/// How many rows and pairs a cartesian cursor held when it closed.
#[derive(Clone, Copy, Default)]
pub(super) struct CartesianSizes {
    rows: usize,
    pairs: usize,
}

/// Cartesian payloads own selected child carriers; graph edges are stable IDs.
/// Right cursors open only after left preview application, using the same arena.
pub(super) struct SelectorCompositionCartesianCursor<S, M>
where
    S: PlanningSolution,
    M: Move<S>,
{
    require_hard_improvement: bool,
    left: CompositionNodeId,
    right: CompositionNodeId,
    rows: Vec<Option<CartesianRow<S, M>>>,
    active_row: Option<ActiveCartesianRow>,
    pairs: Vec<Option<CartesianPair>>,
    context: MoveStreamContext,
}

impl<S, M> SelectorCompositionCartesianCursor<S, M>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
{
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
            rows: Vec::with_capacity(sizes.rows),
            active_row: None,
            pairs: Vec::with_capacity(sizes.pairs),
            context,
        }
    }

    pub(super) fn sizes(&self) -> CartesianSizes {
        CartesianSizes {
            rows: self.rows.len(),
            pairs: self.pairs.len(),
        }
    }
    pub(super) fn left(&self) -> CompositionNodeId {
        self.left
    }
    pub(super) fn right(&self) -> CompositionNodeId {
        self.right
    }

    fn build_candidate(&self, pair_id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        let pair = self.pairs.get(pair_id.index())?.as_ref()?;
        let row = self.rows.get(pair.row_index)?.as_ref()?;
        let right = match row.right_moves.candidate(pair.right_id)? {
            MoveCandidateRef::Borrowed(mov) => mov,
            MoveCandidateRef::Sequential(_) => {
                unreachable!("candidate stores retain owned move carriers")
            }
        };
        let variable_name = if row.left.variable_name() == right.variable_name() {
            row.left.variable_name()
        } else {
            "cartesian_product"
        };
        Some(MoveCandidateRef::Sequential(
            SequentialCompositeMoveRef::from_parts(
                &row.left,
                right,
                row.left.descriptor_index(),
                pair.entity_indices.as_slice(),
                variable_name,
                pair.tabu_signature.as_ref(),
                self.require_hard_improvement,
            ),
        ))
    }

    fn release_row_if_unused(&mut self, row_index: usize) {
        let should_release = self
            .rows
            .get(row_index)
            .and_then(Option::as_ref)
            .is_some_and(|row| {
                self.active_row
                    .as_ref()
                    .is_none_or(|active| active.row_index != row_index)
                    && row.live_pairs == 0
            });
        if should_release {
            let _row = self.rows[row_index]
                .take()
                .expect("unused cartesian row must remain live");
        }
    }

    fn finish_active_row<'a, Flat, FlatState, Resources>(
        &mut self,
        arena: &mut SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>,
    ) where
        Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
    {
        let active = self
            .active_row
            .take()
            .expect("active cartesian row must remain live");
        let row_index = active.row_index;
        arena.close_node(self.right);
        self.release_row_if_unused(row_index);
    }

    fn take_pair<'a, Flat, FlatState, Resources>(
        &mut self,
        arena: &mut SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>,
        index: CandidateId,
    ) -> (M, M, CartesianPair)
    where
        Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
    {
        let pair = self
            .pairs
            .get_mut(index.index())
            .and_then(Option::take)
            .expect("selected cartesian pair must remain live");
        let active = self
            .active_row
            .as_ref()
            .is_some_and(|active| active.row_index == pair.row_index)
            .then(|| {
                self.active_row
                    .take()
                    .expect("selected active cartesian row must remain live")
            });
        let mut row = self.rows[pair.row_index]
            .take()
            .expect("selected cartesian row must remain live");

        if active.is_some() {
            arena.close_node(self.right);
        }

        for sibling in &mut self.pairs {
            if sibling
                .as_ref()
                .is_some_and(|sibling| sibling.row_index == pair.row_index)
            {
                let sibling = sibling
                    .take()
                    .expect("selected cartesian sibling must remain live");
                assert!(row.right_moves.release_candidate(sibling.right_id));
            }
        }

        let left = row.left;
        let right = row.right_moves.take_candidate(pair.right_id);
        (left, right, pair)
    }

    pub(super) fn apply<'a, Flat, FlatState, Resources, D>(
        &mut self,
        arena: &mut SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>,
        index: CandidateId,
        director: &mut D,
    ) where
        Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
        D: Director<S>,
    {
        let (left, right, _) = self.take_pair(arena, index);
        left.apply_owned(director);
        right.apply_owned(director);
    }

    pub(super) fn take<'a, Flat, FlatState, Resources>(
        &mut self,
        arena: &mut SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>,
        index: CandidateId,
    ) -> M
    where
        Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
    {
        let (left, right, pair) = self.take_pair(arena, index);
        let descriptor_index = left.descriptor_index();
        let selected = SequentialCompositeMove::new(
            left,
            right,
            descriptor_index,
            pair.entity_indices,
            pair.tabu_signature,
        )
        .with_require_hard_improvement(self.require_hard_improvement);
        M::from_sequential(selected)
    }

    pub(super) fn next<'a, Flat, FlatState, Resources, D>(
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
                let row_index = active.row_index;
                let row = self.rows[row_index]
                    .as_mut()
                    .expect("active cartesian row must remain live");
                let score_state = director.snapshot_score_state();
                let inspected = crate::heuristic::r#move::composite::with_preview(
                    director,
                    score_state,
                    &row.left,
                    |director, _| {
                        if scan.stopped() {
                            return None;
                        }
                        if !active.right_open {
                            if let Some(cost) = scan.meter() {
                                cost.opens += 1;
                            }
                            arena.open_node(
                                self.right,
                                resources,
                                director,
                                self.context.preview(),
                            );
                            active.right_open = true;
                        }
                        loop {
                            if scan.stopped() {
                                return None;
                            }
                            scan.probe();
                            let Some(id) = arena.pull_at(self.right, director, resources, scan)
                            else {
                                break None;
                            };
                            let metadata = {
                                let right = arena
                                    .candidate_at(self.right, id)
                                    .expect("right candidate must remain valid");
                                scan.probe();
                                if !right.is_doable_with_working_preview(director) {
                                    None
                                } else {
                                    Some((
                                        combined_entity_indices(
                                            row.left.entity_indices(),
                                            right.entity_indices(),
                                        ),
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
                                break Some((arena.take_at(self.right, id), metadata));
                            }
                            assert!(arena.release_at(self.right, id));
                        }
                    },
                );
                // One applied prefix per inspection, even on exhaustion or
                // interruption. Skipped right candidates share that preview.
                if let Some(cost) = scan.meter() {
                    cost.endpoints += row.left.entity_indices().len() as u128;
                    cost.undos += 1;
                }
                if let Some((right, (entity_indices, tabu_signature))) = inspected {
                    let right_id = row.right_moves.push(right);
                    let pair_id = CandidateId::new(self.pairs.len());
                    self.pairs.push(Some(CartesianPair {
                        row_index,
                        right_id,
                        entity_indices,
                        tabu_signature,
                    }));
                    row.live_pairs += 1;
                    return Some(pair_id);
                }
                self.finish_active_row(arena);
            }
            if scan.stopped() {
                return None;
            }
            scan.probe();
            let left_id = arena.pull_at(self.left, director, resources, scan)?;
            let (left_is_doable, left_signature) = {
                let left = arena
                    .candidate_at(self.left, left_id)
                    .expect("left cartesian candidate must remain valid");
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
            let left = arena.take_at(self.left, left_id);
            let row_index = self.rows.len();
            self.rows.push(Some(CartesianRow {
                left,
                right_moves: CandidateStore::new(),
                live_pairs: 0,
            }));
            self.active_row = Some(ActiveCartesianRow {
                row_index,
                left_signature,
                right_open: false,
            });
        }
    }

    pub(super) fn candidate(&self, index: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        self.build_candidate(index)
    }

    pub(super) fn release(&mut self, index: CandidateId) -> bool {
        let Some(pair) = self.pairs.get_mut(index.index()).and_then(Option::take) else {
            return false;
        };
        let row = self.rows[pair.row_index]
            .as_mut()
            .expect("released cartesian row must remain live");
        assert!(row.right_moves.release_candidate(pair.right_id));
        row.live_pairs = row
            .live_pairs
            .checked_sub(1)
            .expect("cartesian row live-pair count must remain positive");
        self.release_row_if_unused(pair.row_index);
        true
    }
}

fn combined_entity_indices(left: &[usize], right: &[usize]) -> SmallVec<[usize; 8]> {
    let mut entity_indices = SmallVec::<[usize; 8]>::new();
    for &entity_index in left.iter().chain(right.iter()) {
        if !entity_indices.contains(&entity_index) {
            entity_indices.push(entity_index);
        }
    }
    entity_indices
}
