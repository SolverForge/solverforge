use super::*;
use crate::builder::selector::types::SequentialMoveCarrier;

// A closing count after each leaf preserves the exact binary trace shape.
// Only the private compiled carrier can package a flat trail into its undo.
pub(crate) struct Nested<'a, S: PlanningSolution, M: Move<S>> {
    pub(crate) leaves: &'a [(usize, usize)],
    pub(crate) moves: &'a [Option<M>],
    pub(crate) split: usize,
    pack: fn(Vec<M::Undo>) -> M::Undo,
    unpack: fn(M::Undo) -> Vec<M::Undo>,
}
impl<'a, S: PlanningSolution, M: SequentialMoveCarrier<S>> Nested<'a, S, M> {
    pub(crate) fn new(moves: &'a [Option<M>], leaves: &'a [(usize, usize)], split: usize) -> Self {
        Self {
            leaves,
            moves,
            split,
            pack: M::pack_trail,
            unpack: M::unpack_trail,
        }
    }
}
impl<S: PlanningSolution, M: Move<S>> Nested<'_, S, M> {
    pub(super) fn identity(&self) -> Option<CandidateTraceIdentity> {
        let mut stack = Vec::new();
        for &(index, close) in self.leaves {
            let m = self.moves[index].as_ref()?;
            stack.push(m.candidate_trace_identity()?);
            for _ in 0..close {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(CandidateTraceIdentity::composite(
                    "sequential_composite",
                    [a, b],
                ));
            }
        }
        debug_assert_eq!(stack.len(), 1);
        stack.pop()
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
    fn side(&self, i: usize) -> &[(usize, usize)] {
        let Some(n) = &self.nested else { return &[] };
        if i == 0 {
            &n.leaves[..n.split]
        } else {
            &n.leaves[n.split..]
        }
    }
    pub(super) fn at(&self, index: usize) -> &'a M {
        self.nested.as_ref().unwrap().moves[index].as_ref().unwrap()
    }
    pub(crate) fn many(&self, i: usize) -> bool {
        self.side(i).len() > 1
    }
    pub(crate) fn check_side<D: Director<S>>(&self, i: usize, d: &mut D) -> bool {
        let side = self.side(i);
        if side.len() < 2 {
            return [self.first, self.second][i].is_doable_with_working_preview(d);
        }
        let mark = d.snapshot_score_state();
        let mut trail = Vec::with_capacity(side.len() - 1);
        let mut ok = true;
        for (index, &(slot, _)) in side.iter().enumerate() {
            let m = self.at(slot);
            if !m.is_doable_with_working_preview(d) {
                ok = false;
                break;
            }
            if index + 1 < side.len() {
                trail.push(m.do_move(d));
            }
        }
        for ((slot, _), u) in side.iter().zip(trail).rev() {
            let m = self.at(*slot);
            m.undo_move(d, u);
        }
        d.restore_score_state(mark);
        ok
    }
    pub(crate) fn apply_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        mut apply: impl FnMut(&M, &mut D) -> Option<M::Undo>,
    ) -> M::Undo {
        let side = self.side(i);
        if side.len() < 2 {
            return apply([self.first, self.second][i], d).expect("single leaf trial");
        }
        let mut trail = Vec::with_capacity(side.len());
        for &(slot, _) in side {
            let m = self.at(slot);
            let Some(u) = apply(m, d) else {
                break;
            };
            trail.push(u);
        }
        (self.nested.as_ref().unwrap().pack)(trail)
    }
    pub(crate) fn undo_side<D: Director<S>>(
        &self,
        i: usize,
        d: &mut D,
        u: M::Undo,
        last: impl FnOnce(&M, &mut D, M::Undo),
    ) {
        let side = self.side(i);
        if side.len() < 2 {
            return last([self.first, self.second][i], d, u);
        }
        let mut trail = (self.nested.as_ref().unwrap().unpack)(u);
        if trail.len() == side.len() {
            last(self.at(side.last().unwrap().0), d, trail.pop().unwrap());
        }
        for ((slot, _), u) in side.iter().zip(trail).rev() {
            let m = self.at(*slot);
            m.undo_move(d, u);
        }
    }
    pub(crate) fn apply_before_last<D: Director<S>>(&self, d: &mut D) {
        if let Some(n) = &self.nested {
            for &(slot, _) in &n.leaves[..n.leaves.len() - 1] {
                let m = self.at(slot);
                m.do_move(d);
            }
        } else {
            self.first.do_move(d);
        }
    }
}
