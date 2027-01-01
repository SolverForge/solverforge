//! Stable union coordinates backed by the canonical scheduling algorithm.
use super::CompositionNodeId;
use crate::heuristic::selector::decorator::vec_union::UnionDiscovery;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use solverforge_config::UnionSelectionOrder;

pub(super) struct SelectorCompositionUnionCursor<'a> {
    pub(super) scheduler: UnionScheduler<'a>,
    eligible: bool,
    children: &'a [CompositionNodeId],
    discovered: UnionDiscovery,
}
impl<'a> SelectorCompositionUnionCursor<'a> {
    pub(super) fn new(
        children: &'a [CompositionNodeId],
        order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: crate::heuristic::selector::decorator::vec_union::UnionWeights<'a>,
        eligible: bool,
    ) -> Self {
        Self {
            eligible,
            scheduler: UnionScheduler::new(children.len(), order, context, weights),
            children,
            discovered: UnionDiscovery::default(),
        }
    }
    pub(super) fn activate(&mut self, node: usize, work: &mut impl crate::stats::choice::Observe) {
        if self.eligible {
            if let Some(w) = work.ledger() {
                self.scheduler.activate(node, w);
            }
        }
    }
    pub(super) fn discover(&mut self, index: usize, id: CandidateId) -> CandidateId {
        self.discovered.push(index, id)
    }
    pub(super) fn coordinate(&self, id: CandidateId) -> Option<(CompositionNodeId, CandidateId)> {
        let (index, child) = self.discovered.resolve(id)?;
        Some((self.children[index], child))
    }
    pub(super) fn remove(&mut self, id: CandidateId) -> Option<(CompositionNodeId, CandidateId)> {
        let (index, child) = self.discovered.remove(id)?;
        Some((self.children[index], child))
    }
    pub(super) fn selector_index(&self, id: CandidateId) -> Option<usize> {
        self.discovered.resolve(id).map(|(index, _)| index)
    }
}
