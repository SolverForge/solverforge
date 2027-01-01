//! One indexed selector-composition declaration arena.
//!
//! The compiled runner supplies frozen leaves. Structural edges are stable
//! coordinates; declaration and stream arenas are owned independently.

use crate::heuristic::r#move::list_kernel::{RepairBudget, RuinUndo};
use crate::heuristic::selector::decorator::vec_union::FixedWeights;
use std::fmt::{self, Debug};
use std::marker::PhantomData;

use solverforge_config::{UnionSelectionOrder, UnionWeighting};
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;

use crate::heuristic::r#move::{Move, SequentialCompositeMove};
use crate::heuristic::selector::move_selector::{MoveStreamContext, ResourceMoveCursor};

use crate::heuristic::r#move::list_kernel::{GroupId, GroupRef, GroupTable, GroupView};
use crate::heuristic::selector::pillar_support::PillarRows;
use crate::heuristic::selector::scalar_neighborhood::{RuntimeScalarMove, RuntimeScalarMoveUndo};

mod cartesian;
mod execution;
mod state;

#[cfg(test)]
mod tests;

pub(crate) use execution::{
    ResourceFamily, SelectorCompositionBorrowedCursor, SelectorCompositionState,
};
pub(crate) use state::{
    CompositionView, OpeningPool, Resolved, RetainedTree, SelectorCompositionCursor,
};

/// A move carrier that can own a selected Cartesian pair.
///
/// The generic compositor never creates a second runtime-specific move union.
/// Each carrier provides its one lossless owned-sequence representation.
pub(crate) trait SequentialMoveCarrier<S>: Move<S> + Sized
where
    S: PlanningSolution,
{
    fn entity_parts(&self) -> (&[usize], &[usize]) {
        (self.entity_indices(), &[])
    }

    fn interval(&self) -> Option<&crate::heuristic::r#move::CompoundScalarMove<'_, S>> {
        None
    }
    fn select_prefix(&mut self, _end: usize) {
        unreachable!("carrier has no interval trial")
    }
    fn is_repair(&self) -> bool {
        false
    }
    fn trial_doable<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        _budget: &mut RepairBudget<'_, F>,
    ) -> bool {
        self.is_doable_with_working_preview(director)
    }
    fn trial<D: Director<S>, F: Fn() -> bool>(
        &self,
        director: &mut D,
        _budget: &mut RepairBudget<'_, F>,
    ) -> Self::Undo {
        self.do_move(director)
    }
    fn undo_trial<D: Director<S>>(
        &self,
        director: &mut D,
        undo: Self::Undo,
        _retained: &mut Option<RuinUndo>,
    ) {
        self.undo_move(director, undo);
    }
    fn replay<D: Director<S>>(&self, _steps: &RuinUndo, _director: &mut D) {
        unreachable!("carrier has no retained repair")
    }

    fn group_id(&self) -> Option<GroupId> {
        None
    }
    fn own_group(self, _: GroupTable) -> Self {
        unreachable!()
    }
    fn group_view<'v>(&'v self, _: GroupRef<'v>) -> GroupView<'v> {
        unreachable!()
    }
    fn group_apply<D: Director<S>>(&self, _: GroupView<'_>, _: &mut D) -> Self::Undo {
        unreachable!()
    }
    fn group_undo<D: Director<S>>(&self, _: GroupView<'_>, _: &mut D) {
        unreachable!()
    }
    fn group_doable<D: Director<S>>(&self, _: GroupView<'_>, _: &D) -> bool {
        unreachable!()
    }
    fn group_signature<D: Director<S>>(&self, _: GroupView<'_>, _: &D) -> crate::MoveTabuSignature {
        unreachable!()
    }
    fn group_identity(&self, _: GroupView<'_>) -> crate::stats::CandidateTraceIdentity {
        unreachable!()
    }
    fn pillar_id(&self) -> Option<usize> {
        None
    }
    fn pillar<'v>(&'v self, _: &'v PillarRows<usize>) -> RuntimeScalarMove<'v, S> {
        unreachable!()
    }
    fn own_pillar(self, _: PillarRows<usize>) -> Self {
        unreachable!()
    }
    fn pack_scalar(_: RuntimeScalarMoveUndo) -> Self::Undo {
        unreachable!()
    }
    fn unpack_scalar(_: Self::Undo) -> RuntimeScalarMoveUndo {
        unreachable!()
    }

    fn retained_index(&self) -> Option<usize> {
        None
    }
    fn pack_trail(trail: Vec<Self::Undo>) -> Self::Undo;
    fn unpack_trail(undo: Self::Undo) -> Vec<Self::Undo>;

    fn from_sequential(composite: SequentialCompositeMove<S, Self>) -> Self;

    fn apply_owned<D: Director<S>>(self, director: &mut D) {
        self.do_move(director);
    }
}

/// A frozen flat leaf set whose stream state belongs to a composition
/// execution, not to the selector definition.
///
/// The stateful opening hook returns the composition cursor directly.
///
/// This intentionally does not inherit the public selector facade. Provider
/// leaves borrow the runner-owned resource only when a reachable child is
/// pulled.
pub(crate) trait ComposedFlat<S, FlatState>
where
    S: PlanningSolution,
{
    fn new_stream_state(&self) -> FlatState;

    fn family_counts(&self) -> Vec<usize> {
        Vec::new()
    }

    fn validate_cursor<D: Director<S>>(&self, score_director: &D);
}

/// Opens a flat's cursor over `&'m self`. The moves `M` it yields may borrow
/// the flat's frozen declaration for `'m`, so no candidate copies slot or
/// access data out of it.
pub(crate) trait StatefulComposedFlat<'m, S, M, FlatState, Resources>:
    ComposedFlat<S, FlatState> + 'm
where
    S: PlanningSolution,
    M: Move<S>,
{
    type Cursor: ResourceMoveCursor<S, M, Resources> + 'm;

    fn size<D: Director<S>>(&self, resources: &Resources, score_director: &D) -> usize;

    fn open_cursor_with_stream_state<D: Director<S>>(
        &'m self,
        stream_state: &mut FlatState,
        resources: &mut Resources,
        score_director: &D,
        context: MoveStreamContext,
    ) -> Self::Cursor;

    fn exchange_openings(
        _: &mut Resources,
        _: &mut Option<Box<OpeningPool<PillarRows<usize>>>>,
        _: &mut crate::heuristic::selector::list_kernel::GroupPools,
        _: Option<usize>,
    ) {
    }

    /// Move a flat source into the indexed product. A true flag pins it for later draws.
    fn retain(
        cursor: &mut Self::Cursor,
        id: crate::heuristic::selector::move_selector::CandidateId,
        _slot: usize,
    ) -> (M, bool) {
        (cursor.take_candidate(id), false)
    }

    /// Return persistent streams on every close. A finished Cartesian row
    /// must not publish pools built against its temporary preview.
    fn reclaim_cursor_state<const ROW_CLOSE: bool>(
        _cursor: &mut Self::Cursor,
        _stream_state: &mut FlatState,
    ) {
    }
}

/// Stable declaration and stream-state coordinate, never a candidate ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompositionNodeId(usize);

impl CompositionNodeId {
    pub(super) fn index(self) -> usize {
        self.0
    }
}

/// Structural variants are closed; arbitrary flat extensions remain concrete.
#[derive(Debug)]
pub(crate) enum SelectorCompositionNode<Flat> {
    Flat(Flat),
    Limited {
        selector: CompositionNodeId,
        selected_count_limit: usize,
    },
    Union {
        selection_order: UnionSelectionOrder,
        weighting: UnionWeighting,
        weights: FixedWeights,
        children: Vec<CompositionNodeId>,
    },
    Cartesian {
        left: CompositionNodeId,
        right: CompositionNodeId,
        require_hard_improvement: bool,
    },
}

/// Built once in postorder, then owned immutably by one solve execution.
/// Children precede parents, and each child has exactly one parent. Thus
/// cursor state can use the same coordinates without sharing mutable leaves.
pub(crate) struct SelectorComposition<S, Flat, FlatState> {
    nodes: Vec<SelectorCompositionNode<Flat>>,
    reconstruction: Vec<bool>,
    _marker: PhantomData<fn() -> (S, FlatState)>,
}

impl<S, Flat, FlatState> SelectorComposition<S, Flat, FlatState> {
    pub(crate) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            reconstruction: Vec::new(),
            _marker: PhantomData,
        }
    }

    pub(crate) fn push(&mut self, node: SelectorCompositionNode<Flat>) -> CompositionNodeId {
        let id = CompositionNodeId(self.nodes.len());
        self.nodes.push(node);
        id
    }

    pub(crate) fn mark_reconstruction(&mut self, lane: usize) {
        self.reconstruction.resize(lane + 1, false);
        self.reconstruction[lane] = true;
    }

    fn root(&self) -> CompositionNodeId {
        CompositionNodeId(
            self.nodes
                .len()
                .checked_sub(1)
                .expect("composition must have a root"),
        )
    }

    fn validate_tree(&self) {
        let mut parents = vec![0; self.nodes.len()];
        for (index, node) in self.nodes.iter().enumerate() {
            let mut child = |id: CompositionNodeId| {
                assert!(
                    id.index() < index,
                    "composition children must precede parents"
                );
                parents[id.index()] += 1;
                assert_eq!(
                    parents[id.index()],
                    1,
                    "composition leaves cannot share mutable state"
                );
            };
            match node {
                SelectorCompositionNode::Flat(_) => {}
                SelectorCompositionNode::Limited { selector, .. } => child(*selector),
                SelectorCompositionNode::Union { children, .. } => {
                    for &id in children {
                        child(id);
                    }
                }
                SelectorCompositionNode::Cartesian { left, right, .. } => {
                    child(*left);
                    child(*right);
                }
            }
        }
        assert!(
            parents[..self.root().index()]
                .iter()
                .all(|&count| count == 1),
            "composition must have one connected root"
        );
    }
}

impl<S, Flat: Debug, FlatState> Debug for SelectorComposition<S, Flat, FlatState> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectorComposition")
            .field("nodes", &self.nodes)
            .finish()
    }
}
