use super::*;
use crate::builder::selector::types::{RetainedTree, SequentialMoveCarrier};

// Only the private compiled carrier can package a flat trail into its undo.
pub(crate) struct Nested<'a, S: PlanningSolution, M: Move<S>> {
    pub(super) tree: RetainedTree<'a, M>,
    pack: fn(Vec<M::Undo>) -> M::Undo,
    unpack: fn(M::Undo) -> Vec<M::Undo>,
}
impl<'a, S: PlanningSolution, M: SequentialMoveCarrier<S>> Nested<'a, S, M> {
    pub(crate) fn new(tree: RetainedTree<'a, M>) -> Self {
        Self {
            tree,
            pack: M::pack_trail,
            unpack: M::unpack_trail,
        }
    }
}
impl<'a, S: PlanningSolution, M: Move<S>> SequentialCompositeMoveRef<'a, S, M> {
    pub(crate) fn with_nested(mut self, n: Nested<'a, S, M>) -> Self {
        self.nested = Some(n);
        self
    }
    pub(crate) fn is_nested(&self) -> bool {
        self.nested.is_some()
    }
    pub(super) fn any_leaf(&self, test: impl Fn(&M) -> bool) -> bool {
        if let Some(n) = &self.nested {
            n.tree.visit(&mut |m| (!test(m)).then_some(())).is_none()
        } else {
            test(self.first) || test(self.second)
        }
    }
    fn branch(&self, i: usize) -> Option<RetainedTree<'a, M>> {
        let side = self.nested.as_ref()?.tree.side(i);
        (side.count() > 1).then_some(side)
    }
    pub(crate) fn many(&self, i: usize) -> bool {
        self.branch(i).is_some()
    }
    pub(crate) fn check_side<D: Director<S>>(&self, i: usize, d: &mut D) -> bool {
        self.check_side_with(i, d, |m, d| m.is_doable_with_working_preview(d))
    }
    pub(crate) fn check_side_with<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        mut check: impl FnMut(&M, &mut D) -> bool,
    ) -> bool {
        let Some(side) = self.branch(i) else {
            return check([self.first, self.second][i], d);
        };
        let mark = d.snapshot_score_state();
        let last = side.count() - 1;
        let mut trail = Vec::with_capacity(last);
        let ok = side
            .visit(&mut |m| {
                check(m, d).then_some(())?;
                if trail.len() < last {
                    trail.push(m.do_move(d));
                }
                Some(())
            })
            .is_some();
        side.reverse_prefix(trail.len(), &mut |m| m.undo_move(d, trail.pop().unwrap()));
        d.restore_score_state(mark);
        ok
    }
    pub(crate) fn apply_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        mut apply: impl FnMut(&M, &mut D) -> Option<M::Undo>,
    ) -> M::Undo {
        let Some(side) = self.branch(i) else {
            return apply([self.first, self.second][i], d).expect("single leaf trial");
        };
        let mut trail = Vec::with_capacity(side.count());
        let _ = side.visit(&mut |m| {
            trail.push(apply(m, d)?);
            Some(())
        });
        (self.nested.as_ref().unwrap().pack)(trail)
    }
    pub(crate) fn undo_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        u: M::Undo,
        last: impl FnOnce(&M, &mut D, M::Undo),
    ) {
        let Some(side) = self.branch(i) else {
            return last([self.first, self.second][i], d, u);
        };
        let mut trail = (self.nested.as_ref().unwrap().unpack)(u);
        let mut terminal = (trail.len() == side.count()).then_some(last);
        side.reverse_prefix(trail.len(), &mut |m| {
            let u = trail.pop().unwrap();
            if let Some(last) = terminal.take() {
                last(m, d, u);
            } else {
                m.undo_move(d, u);
            }
        });
    }
    pub(crate) fn apply_before_last<D: Director<S>>(&self, d: &mut D) {
        if let Some(n) = &self.nested {
            let mut remaining = n.tree.count() - 1;
            let _ = n.tree.visit(&mut |m| {
                remaining = remaining.checked_sub(1)?;
                m.do_move(d);
                Some(())
            });
        } else {
            self.first.do_move(d);
        }
    }
}
