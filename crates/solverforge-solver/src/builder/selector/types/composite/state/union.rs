//! Stable union coordinates backed by the canonical scheduling algorithm.
use super::CompositionNodeId;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use solverforge_config::UnionSelectionOrder;

pub(super) struct SelectorCompositionUnionCursor<'a> {
    pub(super) scheduler: UnionScheduler<'a>,
    eligible: bool,
    discovered: Vec<(usize, CompositionNodeId, CandidateId)>,
}
impl<'a> SelectorCompositionUnionCursor<'a> {
    pub(super) fn new(
        children: &[CompositionNodeId],
        order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: crate::heuristic::selector::decorator::vec_union::UnionWeights<'a>,
        eligible: bool,
    ) -> Self {
        Self {
            eligible,
            scheduler: UnionScheduler::new(children.len(), order, context, weights),
            discovered: Vec::new(),
        }
    }
    pub(super) fn activate(&mut self, node: usize, work: &mut impl crate::stats::choice::Observe) {
        if self.eligible {
            if let Some(w) = work.ledger() {
                self.scheduler.activate(node, w);
            }
        }
    }
    pub(super) fn discover(
        &mut self,
        index: usize,
        child: CompositionNodeId,
        id: CandidateId,
    ) -> CandidateId {
        let global = CandidateId::new(self.discovered.len());
        self.discovered.push((index, child, id));
        global
    }
    pub(super) fn coordinate(&self, id: CandidateId) -> Option<(CompositionNodeId, CandidateId)> {
        let &(_, node, child) = self.discovered.get(id.index())?;
        Some((node, child))
    }
    pub(super) fn selector_index(&self, id: CandidateId) -> Option<usize> {
        self.discovered.get(id.index()).map(|&(index, _, _)| index)
    }
}
