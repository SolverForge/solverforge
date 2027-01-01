use super::*;
use crate::builder::selector::types::{Resolved, RetainedTree, SequentialMoveCarrier};

impl<'a, S: PlanningSolution, M: SequentialMoveCarrier<S>> ProductView<'a, S, M> {
    fn branch(&self, i: usize) -> Option<RetainedTree<'a, M>> {
        let side = self.tree.side(i);
        (side.count() > 1).then_some(side)
    }
    pub(crate) fn many(&self, i: usize) -> bool {
        self.branch(i).is_some()
    }
    pub(super) fn check_side<D: Director<S>>(&self, i: usize, d: &mut D) -> bool {
        self.check_side_with(i, d, |m, d| m.is_doable_with_working_preview(d))
    }
    pub(crate) fn check_side_with<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        mut check: impl FnMut(&Resolved<'a, S, M>, &mut D) -> bool,
    ) -> bool {
        let Some(side) = self.branch(i) else {
            return check(&self.leaf(i), d);
        };
        let mark = d.snapshot_score_state();
        let last = side.count() - 1;
        let mut trail = Vec::with_capacity(last);
        let ok = side
            .visit(&mut |m| {
                let m = side.resolve::<S>(m);
                check(&m, d).then_some(())?;
                if trail.len() < last {
                    trail.push(m.do_move(d));
                }
                Some(())
            })
            .is_some();
        side.reverse_prefix(trail.len(), &mut |m| {
            side.resolve::<S>(m).undo_move(d, trail.pop().unwrap())
        });
        d.restore_score_state(mark);
        ok
    }
    pub(crate) fn apply_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        mut apply: impl FnMut(&Resolved<'a, S, M>, &mut D) -> Option<M::Undo>,
    ) -> M::Undo {
        let Some(side) = self.branch(i) else {
            return apply(&self.leaf(i), d).expect("single leaf trial");
        };
        let mut trail = Vec::with_capacity(side.count());
        let _ = side.visit(&mut |m| {
            trail.push(apply(&side.resolve::<S>(m), d)?);
            Some(())
        });
        M::pack_trail(trail)
    }
    pub(crate) fn undo_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        u: M::Undo,
        last: impl FnOnce(&Resolved<'a, S, M>, &mut D, M::Undo),
    ) {
        let Some(side) = self.branch(i) else {
            return last(&self.leaf(i), d, u);
        };
        let mut trail = M::unpack_trail(u);
        let mut terminal = (trail.len() == side.count()).then_some(last);
        side.reverse_prefix(trail.len(), &mut |m| {
            let m = side.resolve::<S>(m);
            let u = trail.pop().unwrap();
            if let Some(last) = terminal.take() {
                last(&m, d, u);
            } else {
                m.undo_move(d, u);
            }
        });
    }
    pub(crate) fn apply_before_last<D: Director<S>>(&self, d: &mut D) {
        if !self.is_nested() {
            self.leaf(0).do_move(d);
            return;
        }
        let mut remaining = self.tree.count() - 1;
        let _ = self.tree.visit(&mut |m| {
            remaining = remaining.checked_sub(1)?;
            self.tree.resolve::<S>(m).do_move(d);
            Some(())
        });
    }
}
