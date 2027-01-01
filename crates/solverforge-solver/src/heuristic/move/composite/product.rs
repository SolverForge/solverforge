//! A compiled product borrows its endpoints and metadata alongside the retained tree.
use super::*;
use crate::builder::selector::types::{Resolved, RetainedTree, SequentialMoveCarrier};

pub(crate) struct ProductView<'v, S: PlanningSolution, M: SequentialMoveCarrier<S>> {
    endpoints: SequentialCompositeMoveRef<'v, S, M>,
    pub(super) tree: RetainedTree<'v, M>,
}

impl<'v, S: PlanningSolution, M: SequentialMoveCarrier<S>> ProductView<'v, S, M> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        first: &'v M,
        second: &'v M,
        descriptor: usize,
        entities: &'v [usize],
        name: &'v str,
        signature: Option<&'v MoveTabuSignature>,
        hard: bool,
        tree: RetainedTree<'v, M>,
    ) -> Self {
        Self {
            endpoints: SequentialCompositeMoveRef::from_parts(
                first, second, descriptor, entities, name, signature, hard,
            ),
            tree,
        }
    }

    pub(crate) fn first(&self) -> &'v M {
        self.endpoints.first()
    }

    pub(crate) fn second(&self) -> &'v M {
        self.endpoints.second()
    }

    pub(crate) fn leaf(&self, i: usize) -> Resolved<'v, S, M> {
        self.tree.resolve([self.first(), self.second()][i])
    }
    fn direct_pair(&self) -> bool {
        !self.is_nested()
            && self.first().pillar_id().is_none()
            && self.second().pillar_id().is_none()
            && self.first().group_id().is_none()
            && self.second().group_id().is_none()
    }
    pub(crate) fn is_nested(&self) -> bool {
        self.tree.count() > 2
    }

    fn any_leaf(&self, test: impl Fn(&M) -> bool) -> bool {
        if self.is_nested() {
            self.tree.visit(&mut |m| (!test(m)).then_some(())).is_none()
        } else {
            test(self.first()) || test(self.second())
        }
    }
}

impl<S: PlanningSolution, M: SequentialMoveCarrier<S>> Debug for ProductView<'_, S, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProductView")
            .field("endpoints", &self.endpoints)
            .field("leaves", &self.tree.count())
            .finish()
    }
}

impl<S: PlanningSolution, M: SequentialMoveCarrier<S>> Move<S> for ProductView<'_, S, M> {
    type Undo = (M::Undo, M::Undo);

    fn is_doable<D: Director<S>>(&self, d: &D) -> bool {
        if self.direct_pair() {
            return self.endpoints.is_doable(d);
        }
        let mut preview = SequentialPreviewDirector::from_director(d);
        self.is_doable_with_working_preview(&mut preview)
    }

    fn is_doable_with_working_preview<D: Director<S>>(&self, d: &mut D) -> bool {
        if self.direct_pair() {
            return self.endpoints.is_doable_with_working_preview(d);
        }
        let mark = d.snapshot_score_state();
        if !self.check_side(0, d) {
            return false;
        }
        let left = self.apply_side(0, d, |m, d| Some(m.do_move(d)));
        let ok = self.check_side(1, d);
        self.undo_side(0, d, left, |m, d, u| m.undo_move(d, u));
        d.restore_score_state(mark);
        ok
    }

    fn do_move<D: Director<S>>(&self, d: &mut D) -> Self::Undo {
        if self.direct_pair() {
            return self.endpoints.do_move(d);
        }
        let mut apply = |i| self.apply_side(i, d, |m, d| Some(m.do_move(d)));
        (apply(0), apply(1))
    }

    fn undo_move<D: Director<S>>(&self, d: &mut D, u: Self::Undo) {
        if self.direct_pair() {
            return self.endpoints.undo_move(d, u);
        }
        self.undo_side(1, d, u.1, |m, d, u| m.undo_move(d, u));
        self.undo_side(0, d, u.0, |m, d, u| m.undo_move(d, u));
    }

    fn descriptor_index(&self) -> usize {
        self.endpoints.descriptor_index()
    }

    fn entity_indices(&self) -> &[usize] {
        self.endpoints.entity_indices()
    }

    fn variable_name(&self) -> &str {
        self.endpoints.variable_name()
    }

    fn requires_hard_improvement(&self) -> bool {
        self.endpoints.require_hard_improvement || self.any_leaf(M::requires_hard_improvement)
    }

    fn requires_score_improvement(&self) -> bool {
        self.any_leaf(M::requires_score_improvement)
    }

    fn left_solution_unchanged(&self, undo: &Self::Undo) -> bool {
        !self.is_nested() && self.endpoints.left_solution_unchanged(undo)
    }

    fn left_lists_reversed<D: Director<S>>(&self, undo: &Self::Undo, d: &D) -> bool {
        !self.is_nested() && self.endpoints.left_lists_reversed(undo, d)
    }

    fn tabu_signature<D: Director<S>>(&self, d: &D) -> Cow<'_, MoveTabuSignature> {
        self.endpoints.tabu_signature(d)
    }

    fn candidate_trace_identity(&self) -> Option<CandidateTraceIdentity> {
        if !self.direct_pair() {
            self.tree.identity::<S>()
        } else {
            self.endpoints.candidate_trace_identity()
        }
    }

    fn for_each_affected_entity<V: FnMut(MoveAffectedEntity<'_>)>(&self, visitor: &mut V) {
        if self.direct_pair() {
            return self.endpoints.for_each_affected_entity(visitor);
        }
        self.tree
            .visit(&mut |m| {
                self.tree.resolve::<S>(m).for_each_affected_entity(visitor);
                Some(())
            })
            .expect("live nested candidate");
    }
}
