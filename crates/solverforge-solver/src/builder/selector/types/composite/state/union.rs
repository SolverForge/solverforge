//! Stable union coordinates backed by the canonical scheduling algorithm.
use super::CompositionNodeId;
use crate::heuristic::selector::decorator::UnionScheduler;
use crate::heuristic::selector::move_selector::{CandidateId, MoveStreamContext};
use solverforge_config::UnionSelectionOrder;

pub(super) struct SelectorCompositionUnionCursor {
    scheduler: UnionScheduler,
    eligible: bool,
    discovered: Vec<(usize, CompositionNodeId, CandidateId)>,
}
impl SelectorCompositionUnionCursor {
    pub(super) fn new(
        children: &[CompositionNodeId],
        order: UnionSelectionOrder,
        context: MoveStreamContext,
        weights: Vec<u64>,
        eligible: bool,
    ) -> Self {
        Self {
            eligible,
            scheduler: UnionScheduler::new(children.len(), order, context, weights),
            discovered: Vec::new(),
        }
    }
    pub(super) fn next<W: crate::stats::choice::Observe>(
        &mut self,
        children: &[CompositionNodeId],
        node: usize,
        work: &mut W,
        mut pull: impl FnMut(CompositionNodeId, &mut W) -> Option<CandidateId>,
    ) -> Option<CandidateId> {
        if self.eligible {
            if let Some(w) = work.ledger() {
                self.scheduler.activate(node, w);
            }
        }
        let (index, id) =
            self.scheduler
                .next_observed(children.len(), node, work, |index, work| {
                    pull(children[index], work)
                })?;
        let global = CandidateId::new(self.discovered.len());
        self.discovered.push((index, children[index], id));
        Some(global)
    }
    pub(super) fn coordinate(&self, id: CandidateId) -> Option<(CompositionNodeId, CandidateId)> {
        let &(_, node, child) = self.discovered.get(id.index())?;
        Some((node, child))
    }
    pub(super) fn selector_index(&self, id: CandidateId) -> Option<usize> {
        self.discovered.get(id.index()).map(|&(index, _, _)| index)
    }
}
