//! Indexed mutable cursor arena over one immutable declaration arena.

use super::cartesian::{CartesianSizes, Scan, SelectorCompositionCartesianCursor};
use super::{
    ComposedFlat, CompositionNodeId, SelectorComposition, SelectorCompositionNode,
    SequentialMoveCarrier, StatefulComposedFlat,
};
use crate::heuristic::selector::decorator::{
    resolve_union_weights, union_child_context, LimitedCursorBudget,
};
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveCandidateRef, MoveStreamContext, ResourceMoveCursor,
};
use crate::stats::choice::Observe;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;
mod union;
use union::SelectorCompositionUnionCursor;

/// Retained leaf states use declaration coordinates. Structural nodes own no
/// duplicate state graph; their edges remain in the immutable declaration.
pub(super) struct SelectorCompositionStreamState<FlatState> {
    pub(super) leaves: Vec<Option<FlatState>>,
    /// Per cartesian node, the row and pair counts its last cursor reached,
    /// so the next step's cursor allocates its row and pair lists once at
    /// that size instead of regrowing them pull by pull.
    pub(super) cartesian_sizes: Vec<CartesianSizes>,
}

pub(super) fn new_stream_state<S, Flat, FlatState>(
    selector: &SelectorComposition<S, Flat, FlatState>,
) -> SelectorCompositionStreamState<FlatState>
where
    S: PlanningSolution,
    Flat: ComposedFlat<S, FlatState>,
{
    selector.validate_tree();
    SelectorCompositionStreamState {
        leaves: selector
            .nodes
            .iter()
            .map(|node| match node {
                SelectorCompositionNode::Flat(flat) => Some(flat.new_stream_state()),
                _ => None,
            })
            .collect(),
        cartesian_sizes: vec![CartesianSizes::default(); selector.nodes.len()],
    }
}

/// Structural cursor state. A flat node's cursor lives in its own slot, so a
/// structural pull moves only this small node, never a leaf cursor.
#[allow(clippy::large_enum_variant)]
enum CursorNode<S, M>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
{
    Flat,
    Limited {
        child: CompositionNodeId,
        budget: LimitedCursorBudget,
    },
    Union(SelectorCompositionUnionCursor),
    Cartesian(SelectorCompositionCartesianCursor<S, M>),
}

/// Only IDs connect nodes. Taking a node for a recursive pull gives exclusive
/// access to descendants without aliasing or storing self-references.
pub(crate) struct SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
{
    selector: &'a SelectorComposition<S, Flat, FlatState>,
    stream_state: SelectorCompositionStreamState<FlatState>,
    nodes: Vec<Option<CursorNode<S, M>>>,
    flats: Vec<Option<Flat::Cursor>>,
}

pub(super) fn open_cursor_with_owned_stream_state<'a, S, M, Flat, FlatState, Resources, D>(
    selector: &'a SelectorComposition<S, Flat, FlatState>,
    stream_state: SelectorCompositionStreamState<FlatState>,
    resources: &mut Resources,
    director: &D,
    context: MoveStreamContext,
) -> SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
    D: Director<S>,
{
    let mut cursor = SelectorCompositionCursor {
        selector,
        stream_state,
        nodes: (0..selector.nodes.len()).map(|_| None).collect(),
        flats: (0..selector.nodes.len()).map(|_| None).collect(),
    };
    cursor.open_node(selector.root(), resources, director, context);
    cursor
}

impl<'a, S, M, Flat, FlatState, Resources>
    SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
{
    pub(super) fn into_stream_state(self) -> SelectorCompositionStreamState<FlatState> {
        // Return pooled leaf state from live cursors before they drop, then
        // transfer the retained states back to their owner.
        let mut this = self;
        for (id, cursor) in this.flats.iter_mut().enumerate() {
            if let (Some(cursor), Some(leaf_state)) =
                (cursor.as_mut(), this.stream_state.leaves[id].as_mut())
            {
                Flat::reclaim_cursor_state::<false>(cursor, leaf_state);
            }
        }
        drop(this.flats);
        for (id, node) in this.nodes.iter().enumerate() {
            if let Some(CursorNode::Cartesian(cursor)) = node {
                this.stream_state.cartesian_sizes[id] = cursor.sizes();
            }
        }
        drop(this.nodes);
        this.stream_state
    }

    pub(super) fn open_node<D: Director<S>>(
        &mut self,
        id: CompositionNodeId,
        resources: &mut Resources,
        director: &D,
        context: MoveStreamContext,
    ) {
        assert!(
            self.nodes[id.index()].is_none(),
            "composition node already open"
        );
        let node = match &self.selector.nodes[id.index()] {
            SelectorCompositionNode::Flat(flat) => {
                self.flats[id.index()] = Some(
                    flat.open_cursor_with_stream_state(
                        self.stream_state.leaves[id.index()]
                            .as_mut()
                            .expect("flat state must exist"),
                        resources,
                        director,
                        context,
                    ),
                );
                CursorNode::Flat
            }
            SelectorCompositionNode::Limited {
                selector,
                selected_count_limit,
            } => {
                let child = *selector;
                let limit = *selected_count_limit;
                self.open_node(child, resources, director, context);
                CursorNode::Limited {
                    child,
                    budget: LimitedCursorBudget::new(limit),
                }
            }
            SelectorCompositionNode::Union {
                selection_order,
                weighting,
                weights,
                children,
            } => {
                let child_context = union_child_context(*selection_order, context);
                let sizes = match weighting {
                    solverforge_config::UnionWeighting::CandidateCount => children
                        .iter()
                        .map(|&child| self.selector_size(child, director))
                        .collect(),
                    _ => vec![0; children.len()],
                };
                let mut resolved = resolve_union_weights(*weighting, weights, &sizes);
                if context.escape() {
                    self.selector.promote_reconstruction(id, &mut resolved);
                }
                let union = SelectorCompositionUnionCursor::new(
                    children,
                    *selection_order,
                    context,
                    resolved,
                    *weighting != solverforge_config::UnionWeighting::CandidateCount,
                );
                // A disabled child is never scheduled, so it is never opened.
                for (index, &child) in children.iter().enumerate() {
                    if union_child_enabled(*weighting, weights, index) {
                        self.open_node(child, resources, director, child_context);
                    }
                }
                CursorNode::Union(union)
            }
            SelectorCompositionNode::Cartesian {
                left,
                right,
                require_hard_improvement,
            } => {
                let (left, right, require) = (*left, *right, *require_hard_improvement);
                self.validate_cursor(right, director);
                self.open_node(left, resources, director, context);
                CursorNode::Cartesian(SelectorCompositionCartesianCursor::new(
                    require,
                    left,
                    right,
                    context,
                    self.stream_state.cartesian_sizes[id.index()],
                ))
            }
        };
        self.nodes[id.index()] = Some(node);
    }

    pub(super) fn close_node(&mut self, id: CompositionNodeId) {
        let Some(node) = self.nodes[id.index()].take() else {
            return;
        };
        match node {
            CursorNode::Flat => {
                let i = id.index();
                let cursor = self.flats[i].as_mut().expect("open flat");
                let state = self.stream_state.leaves[i].as_mut().expect("flat state");
                Flat::reclaim_cursor_state::<true>(cursor, state);
                self.flats[i] = None;
            }
            CursorNode::Limited { child, .. } => self.close_node(child),
            CursorNode::Union(_) => {
                let SelectorCompositionNode::Union { children, .. } =
                    &self.selector.nodes[id.index()]
                else {
                    unreachable!()
                };
                for &child in children {
                    self.close_node(child);
                }
            }
            CursorNode::Cartesian(cursor) => {
                self.stream_state.cartesian_sizes[id.index()] = cursor.sizes();
                self.close_node(cursor.left());
                self.close_node(cursor.right());
            }
        }
    }

    fn selector_size<D: Director<S>>(&self, id: CompositionNodeId, director: &D) -> usize {
        match &self.selector.nodes[id.index()] {
            SelectorCompositionNode::Flat(flat) => flat.size(director),
            SelectorCompositionNode::Limited {
                selector,
                selected_count_limit,
            } => self
                .selector_size(*selector, director)
                .min(*selected_count_limit),
            SelectorCompositionNode::Union {
                weighting,
                weights,
                children,
                ..
            } => children
                .iter()
                .enumerate()
                .filter(|&(index, _)| union_child_enabled(*weighting, weights, index))
                .map(|(_, &child)| self.selector_size(child, director))
                .sum(),
            SelectorCompositionNode::Cartesian { left, right, .. } => self
                .selector_size(*left, director)
                .saturating_mul(self.selector_size(*right, director)),
        }
    }

    fn validate_cursor<D: Director<S>>(&self, id: CompositionNodeId, director: &D) {
        match &self.selector.nodes[id.index()] {
            SelectorCompositionNode::Flat(flat) => flat.validate_cursor(director),
            SelectorCompositionNode::Limited { selector, .. } => {
                self.validate_cursor(*selector, director)
            }
            SelectorCompositionNode::Union { children, .. } => {
                for &child in children {
                    self.validate_cursor(child, director);
                }
            }
            SelectorCompositionNode::Cartesian { left, right, .. } => {
                self.validate_cursor(*left, director);
                self.validate_cursor(*right, director);
            }
        }
    }

    pub(super) fn pull_at<D: Director<S>>(
        &mut self,
        node_id: CompositionNodeId,
        director: &mut D,
        resources: &mut Resources,
        work: &mut Scan<'_, impl Observe>,
    ) -> Option<CandidateId> {
        if work.cancelled {
            return None;
        }
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            if let Some(w) = work.ledger() {
                w.node = node_id.index();
            }
            return cursor.pull_observed(director, resources, work);
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        let result = match &mut node {
            CursorNode::Flat => unreachable!("flat cursors are pulled in place"),
            CursorNode::Limited { child, budget } => {
                if !budget.can_pull() {
                    None
                } else {
                    let result = self.pull_at(*child, director, resources, work);
                    if result.is_some() {
                        budget.record_pull();
                    }
                    result
                }
            }
            CursorNode::Union(cursor) => {
                let SelectorCompositionNode::Union { children, .. } =
                    &self.selector.nodes[node_id.index()]
                else {
                    unreachable!()
                };
                cursor.next(children, node_id.index(), work, |child, work| {
                    self.pull_at(child, director, resources, work)
                })
            }
            CursorNode::Cartesian(_) if work.ledger().is_some_and(|w| w.defer_effect()) => None,
            CursorNode::Cartesian(cursor) => work.product(node_id.index(), |scan| {
                cursor.next(self, director, resources, scan)
            }),
        };
        self.nodes[node_id.index()] = Some(node);
        result
    }

    pub(super) fn candidate_at(
        &self,
        node: CompositionNodeId,
        id: CandidateId,
    ) -> Option<MoveCandidateRef<'_, S, M>> {
        match self.nodes[node.index()].as_ref()? {
            CursorNode::Flat => self.flats[node.index()].as_ref()?.candidate(id),
            CursorNode::Limited { child, .. } => self.candidate_at(*child, id),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor.coordinate(id)?;
                self.candidate_at(child, id)
            }
            CursorNode::Cartesian(cursor) => cursor.candidate(id),
        }
    }

    pub(super) fn take_at(&mut self, node_id: CompositionNodeId, id: CandidateId) -> M {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            return cursor.take_candidate(id);
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        let result = match &mut node {
            CursorNode::Flat => unreachable!("flat cursors are taken from in place"),
            CursorNode::Limited { child, .. } => self.take_at(*child, id),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor
                    .coordinate(id)
                    .expect("selected union candidate must exist");
                self.take_at(child, id)
            }
            CursorNode::Cartesian(cursor) => cursor.take(self, id),
        };
        self.nodes[node_id.index()] = Some(node);
        result
    }

    pub(super) fn release_at(&mut self, node_id: CompositionNodeId, id: CandidateId) -> bool {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            return cursor.release_candidate(id);
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        let result = match &mut node {
            CursorNode::Flat => unreachable!("flat cursors release in place"),
            CursorNode::Limited { child, .. } => self.release_at(*child, id),
            CursorNode::Union(cursor) => cursor
                .coordinate(id)
                .is_some_and(|(child, id)| self.release_at(child, id)),
            CursorNode::Cartesian(cursor) => cursor.release(id),
        };
        self.nodes[node_id.index()] = Some(node);
        result
    }

    fn apply_at<D: Director<S>>(
        &mut self,
        node_id: CompositionNodeId,
        id: CandidateId,
        director: &mut D,
    ) {
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            cursor.apply_owned_candidate(id, director);
            return;
        }
        let mut node = self.nodes[node_id.index()]
            .take()
            .expect("composition cursor must be open");
        match &mut node {
            CursorNode::Flat => unreachable!("flat cursors apply in place"),
            CursorNode::Limited { child, .. } => self.apply_at(*child, id, director),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor
                    .coordinate(id)
                    .expect("selected union candidate must exist");
                self.apply_at(child, id, director);
            }
            CursorNode::Cartesian(cursor) => cursor.apply(self, id, director),
        }
        self.nodes[node_id.index()] = Some(node);
    }

    fn selector_index_at(&self, node: CompositionNodeId, id: CandidateId) -> Option<usize> {
        match self.nodes[node.index()].as_ref()? {
            CursorNode::Flat => self.flats[node.index()].as_ref()?.selector_index(id),
            CursorNode::Limited { child, .. } => self.selector_index_at(*child, id),
            CursorNode::Union(cursor) => cursor.selector_index(id),
            CursorNode::Cartesian(_) => None,
        }
    }
}

impl<'a, S, M, Flat, FlatState, Resources> ResourceMoveCursor<S, M, Resources>
    for SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
{
    fn next_candidate_with_resources<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
    ) -> Option<CandidateId> {
        self.pull_observed(director, resources, &mut ())
    }
    fn pull_observed<D: Director<S>>(
        &mut self,
        director: &mut D,
        resources: &mut Resources,
        work: &mut impl crate::stats::choice::Observe,
    ) -> Option<CandidateId> {
        self.pull_at(
            self.selector.root(),
            director,
            resources,
            &mut Scan {
                work,
                preview: false,
                cancelled: false,
            },
        )
    }
    fn candidate(&self, id: CandidateId) -> Option<MoveCandidateRef<'_, S, M>> {
        self.candidate_at(self.selector.root(), id)
    }
    fn take_candidate(&mut self, id: CandidateId) -> M {
        self.take_at(self.selector.root(), id)
    }
    fn apply_owned_candidate<D: Director<S>>(&mut self, id: CandidateId, director: &mut D) {
        self.apply_at(self.selector.root(), id, director);
    }
    fn release_candidate(&mut self, id: CandidateId) -> bool {
        self.release_at(self.selector.root(), id)
    }
    fn selector_index(&self, id: CandidateId) -> Option<usize> {
        self.selector_index_at(self.selector.root(), id)
    }
}

/// Whether a union child takes part: every child does, except one a fixed
/// weighting gives weight `0`, which is disabled.
fn union_child_enabled(
    weighting: solverforge_config::UnionWeighting,
    weights: &[u64],
    index: usize,
) -> bool {
    !(weighting == solverforge_config::UnionWeighting::Fixed && weights[index] == 0)
}
