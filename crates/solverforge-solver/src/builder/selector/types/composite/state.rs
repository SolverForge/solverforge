//! Indexed mutable cursor arena over one immutable declaration arena.

use super::cartesian::{CartesianSizes, Scan, SelectorCompositionCartesianCursor};
use super::{
    ComposedFlat, CompositionNodeId, SelectorComposition, SelectorCompositionNode,
    SequentialMoveCarrier, StatefulComposedFlat,
};
use crate::heuristic::selector::decorator::vec_union::FixedWeights;
use crate::heuristic::selector::decorator::{
    resolve_union_weights, union_child_context, LimitedCursorBudget, UnionScheduler,
};
use crate::heuristic::selector::move_selector::{
    CandidateId, MoveStreamContext, ResourceMoveCursor,
};
use crate::stats::choice::Observe;
use solverforge_core::domain::PlanningSolution;
use solverforge_scoring::Director;
mod resolved;
pub(crate) use resolved::Resolved;
mod retained;
mod union;
mod view;
use retained::Retained;
pub(super) use retained::{Handle, Pair};
pub(crate) use retained::{OpeningPool, RetainedTree};
use union::SelectorCompositionUnionCursor;
pub(crate) use view::CompositionView;

/// Retained leaf states use declaration coordinates. Structural nodes own no
/// duplicate state graph; their edges remain in the immutable declaration.
pub(super) struct SelectorCompositionStreamState<FlatState> {
    pub(super) leaves: Vec<Option<FlatState>>,
    /// Previous Cartesian sizes reserve row and pair lists on the next open.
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

/// Structural state stays in the arena across union and limited pulls.
#[allow(clippy::large_enum_variant)]
enum CursorNode<'a> {
    Flat,
    Limited {
        child: CompositionNodeId,
        budget: LimitedCursorBudget,
    },
    Union(SelectorCompositionUnionCursor<'a>),
    Cartesian(SelectorCompositionCartesianCursor),
}

/// Only IDs connect nodes. A child cannot reopen or close an ancestor.
pub(crate) struct SelectorCompositionCursor<'a, S, M, Flat, FlatState, Resources>
where
    S: PlanningSolution,
    M: SequentialMoveCarrier<S>,
    Flat: StatefulComposedFlat<'a, S, M, FlatState, Resources>,
{
    selector: &'a SelectorComposition<S, Flat, FlatState>,
    stream_state: SelectorCompositionStreamState<FlatState>,
    nodes: Vec<Option<CursorNode<'a>>>,
    flats: Vec<Option<Flat::Cursor>>,
    retained: Retained<M>,
    marker: std::marker::PhantomData<fn() -> (M, Resources)>,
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
        retained: Retained::new(),
        marker: std::marker::PhantomData,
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
                let promoted = if context.escape() && id == self.selector.root() {
                    self.selector.reconstruction.as_slice()
                } else {
                    &[]
                };
                let resolved =
                    resolve_union_weights(*weighting, weights, children.len(), promoted, |i| {
                        self.selector_size(children[i], resources, director)
                    });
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
                self.unpin(i);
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
                if let Some(left) = cursor.active_left() {
                    self.release_handle(left);
                }
            }
        }
    }

    fn selector_size<D: Director<S>>(
        &self,
        id: CompositionNodeId,
        resources: &Resources,
        director: &D,
    ) -> usize {
        match &self.selector.nodes[id.index()] {
            SelectorCompositionNode::Flat(flat) => flat.size(resources, director),
            SelectorCompositionNode::Limited {
                selector,
                selected_count_limit,
            } => self
                .selector_size(*selector, resources, director)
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
                .map(|(_, &child)| self.selector_size(child, resources, director))
                .sum(),
            SelectorCompositionNode::Cartesian { left, right, .. } => self
                .selector_size(*left, resources, director)
                .saturating_mul(self.selector_size(*right, resources, director)),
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
        if work.is_cancelled() {
            return None;
        }
        if let Some(cursor) = self.flats[node_id.index()].as_mut() {
            if let Some(w) = work.ledger() {
                w.node = node_id.index();
            }
            if !work.preview {
                return cursor.pull_observed(director, resources, work);
            }
            Flat::exchange_openings(
                resources,
                &mut self.retained.pillars,
                &mut self.retained.groups,
                Some(node_id.index()),
            );
            let id = cursor.pull_observed(director, resources, work);
            Flat::exchange_openings(
                resources,
                &mut self.retained.pillars,
                &mut self.retained.groups,
                None,
            );
            return id;
        }
        let node = node_id.index();
        match self.nodes[node]
            .as_mut()
            .expect("composition cursor must be open")
        {
            CursorNode::Flat => unreachable!("flat cursors are pulled in place"),
            CursorNode::Limited { child, budget } => {
                if !budget.can_pull() {
                    return None;
                }
                let child = *child;
                let id = self.pull_at(child, director, resources, work)?;
                let Some(CursorNode::Limited { budget, .. }) = &mut self.nodes[node] else {
                    unreachable!()
                };
                budget.record_pull();
                Some(id)
            }
            CursorNode::Union(cursor) => {
                let SelectorCompositionNode::Union { children, .. } = &self.selector.nodes[node]
                else {
                    unreachable!()
                };
                cursor.activate(node, work);
                let (index, id) = UnionScheduler::next_in(
                    self,
                    |arena| &mut arena.union_at(node).scheduler,
                    children.len(),
                    node,
                    work,
                    |arena, index, work| arena.pull_at(children[index], director, resources, work),
                )?;
                Some(self.union_at(node).discover(index, id))
            }
            CursorNode::Cartesian(_) if work.ledger().is_some_and(|w| w.defer_effect()) => None,
            CursorNode::Cartesian(_) => work.product(node, |scan| {
                let Some(CursorNode::Cartesian(mut cursor)) = self.nodes[node].take() else {
                    unreachable!()
                };
                let result = cursor.next(self, director, resources, scan);
                self.nodes[node] = Some(CursorNode::Cartesian(cursor));
                result
            }),
        }
    }

    #[cfg(test)]
    pub(super) fn intervals(&mut self, node: CompositionNodeId) -> &[u128] {
        self.union_at(node.index()).scheduler.intervals()
    }

    fn union_at(&mut self, node: usize) -> &mut SelectorCompositionUnionCursor<'a> {
        let Some(CursorNode::Union(cursor)) = &mut self.nodes[node] else {
            unreachable!()
        };
        cursor
    }

    pub(super) fn candidate_at(
        &self,
        node: CompositionNodeId,
        id: CandidateId,
    ) -> Option<CompositionView<'_, S, M>> {
        match self.nodes[node.index()].as_ref()? {
            CursorNode::Flat => {
                use crate::phase::localsearch::TrialView;
                let m = self.flats[node.index()]
                    .as_ref()?
                    .candidate(id)?
                    .into_leaf();
                if let Some(index) = m.retained_index() {
                    return self.view(Handle::Leaf(index));
                }
                self.retained.resolve(m).map(CompositionView::Borrowed)
            }
            CursorNode::Limited { child, .. } => self.candidate_at(*child, id),
            CursorNode::Union(cursor) => {
                let (child, id) = cursor.coordinate(id)?;
                self.candidate_at(child, id)
            }
            CursorNode::Cartesian(cursor) => self.view(cursor.handle(id)?),
        }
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
    type View<'v>
        = CompositionView<'v, S, M>
    where
        Self: 'v,
        M: 'v;
    fn candidate(&self, id: CandidateId) -> Option<CompositionView<'_, S, M>> {
        self.candidate_at(self.selector.root(), id)
    }
    fn take_retained_signature(&mut self, id: CandidateId) -> Option<crate::MoveTabuSignature> {
        self.take_signature_at(self.selector.root(), id)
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
    weights: &FixedWeights,
    index: usize,
) -> bool {
    !(weighting == solverforge_config::UnionWeighting::Fixed && weights.weight(index) == 0)
}
